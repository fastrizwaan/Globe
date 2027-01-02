// SPDX-License-Identifier: GPL-3.0-or-later
//! What pages ask of the user: dialogs, pickers, menus and permissions.
use crate::{address_panels, app, engine::{self, Event, Kind}, extensions, ffi, store, tab::Tab, window::Window};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::Value;
use std::{cell::Cell, rc::Rc};

fn origin(tab: &Tab) -> String {
    let host = store::host(&tab.url.borrow());
    if host.is_empty() { "This page".into() } else { host }
}

/// Shows a dialog, and calls back once with the ID of the response.
pub fn present(tab: &Tab, dialog: &adw::AlertDialog, answer: impl Fn(&str) + 'static) {
    app::show_tab(tab);
    dialog.connect_response(None, move |_, response| answer(response));
    dialog.connect_closed({
        let tab = tab.clone();
        move |dialog| {
            tab.dialog.borrow_mut().take_if(|current| current == dialog);
            tab.focus();
        }
    });
    let before = tab.dialog.replace(Some(dialog.clone()));
    if let Some(before) = before {
        before.close();
    }
    dialog.present(Some(&tab.root));
}

pub fn dialog(heading: &str, body: &str, cancel: Option<&str>, accept: &str) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    if let Some(cancel) = cancel {
        dialog.add_response("cancel", cancel);
    }
    dialog.add_response("ok", accept);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response(if cancel.is_some() { "cancel" } else { "ok" });
    dialog
}

pub fn ask(tab: &Tab, event: Event) {
    let (id, text) = (event.id, event.text().to_owned());
    let site = origin(tab);
    match event.kind {
        Kind::Alert => present(tab, &dialog(&site, &text, None, "_OK"), move |_| unsafe { ffi::gb_answer_alert(id) }),
        Kind::Confirm => present(tab, &dialog(&site, &text, Some("_Cancel"), "_OK"), move |response| unsafe { ffi::gb_answer_yes_no(id, response == "ok") }),
        Kind::Prompt => {
            let dialog = dialog(&site, &text, Some("_Cancel"), "_OK");
            let entry = gtk::Entry::builder().text(event.s2.as_deref().unwrap_or("")).activates_default(true).build();
            dialog.set_extra_child(Some(&entry));
            dialog.set_focus(Some(&entry));
            present(tab, &dialog, move |response| engine::answer_prompt(id, (response == "ok").then(|| entry.text()).as_deref()));
        }
        Kind::BeforeUnload => {
            let dialog = dialog("Leave Page?", "Changes that you made may not be saved.", Some("_Stay"), "_Leave");
            dialog.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
            let asked = tab.clone();
            present(tab, &dialog, move |response| {
                if response != "ok" {
                    // Or the page would seem stuck the next time, and close without asking.
                    asked.close_requested.set(None);
                    app::closing_was_declined();
                }
                unsafe { ffi::gb_answer_yes_no(id, response == "ok") };
            });
        }
        Kind::ExternalUrl => {
            let body = format!("{site} wants to open {text} in {}.", event.s2.as_deref().unwrap_or("another app"));
            present(tab, &dialog("Open Another App?", &body, Some("_Cancel"), "_Open"), move |response| unsafe { ffi::gb_answer_yes_no(id, response == "ok") });
        }
        Kind::PasteConfirm => {
            let body = format!("{site} wants to read what you copied.");
            present(tab, &dialog("Allow Pasting?", &body, Some("_Deny"), "_Paste"), move |response| unsafe { ffi::gb_answer_yes_no(id, response == "ok") });
        }
        Kind::Permission => {
            let what = ["use your camera", "know your location", "use your microphone", "show notifications"].get(event.a as usize).copied().unwrap_or("do this");
            let dialog = adw::AlertDialog::new(Some("Allow Access?"), Some(&format!("{} wants to {what}.", store::host(&text))));
            dialog.add_responses(&[("block", "_Block"), ("once", "Allow _Once"), ("always", "_Allow")]);
            dialog.set_close_response("dismiss");
            present(tab, &dialog, move |response| {
                let outcome = match response { "always" => 0, "once" => 1, "block" => 2, _ => 3 };
                unsafe { ffi::gb_answer_permission(id, outcome) };
            });
        }
        Kind::Auth => {
            let dialog = dialog("Sign In", &format!("{} asks for a user name and a password.", store::host(&text)), Some("_Cancel"), "_Sign In");
            let user = adw::EntryRow::builder().title("User Name").build();
            let password = adw::PasswordEntryRow::builder().title("Password").activates_default(true).build();
            let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
            list.append(&user);
            list.append(&password);
            dialog.set_extra_child(Some(&list));
            dialog.set_focus(Some(&user));
            present(tab, &dialog, move |response| {
                let (user, password) = (user.text(), password.text());
                engine::answer_auth(id, (response == "ok").then_some((&*user, &*password)));
            });
        }
        _ => {}
    }
}

fn window_of(tab: &Tab) -> Option<gtk::Window> {
    tab.root.root().and_downcast()
}

/// For a picker of the page, which the page can take back. The kinds are those of the event for that.
fn withdrawable(tab: &Tab, kind: usize) -> gio::Cancellable {
    let cancellable = gio::Cancellable::new();
    tab.pickers[kind].replace(Some(cancellable.clone()));
    cancellable
}

pub fn pick_files(tab: &Tab, event: Event) {
    let id = event.id;
    let filter = gtk::FileFilter::new();
    let mut wanted = false;
    for line in event.text().lines() {
        wanted = true;
        match line.strip_prefix('.') {
            Some(suffix) => filter.add_suffix(suffix.trim_start_matches('.')),
            None => filter.add_mime_type(line),
        }
    }
    filter.set_name(Some("Accepted Files"));
    let all = gtk::FileFilter::new();
    all.set_name(Some("All Files"));
    all.add_pattern("*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    if wanted {
        filters.append(&filter);
    }
    filters.append(&all);
    let picker = gtk::FileDialog::builder().modal(true).filters(&filters).build();
    let paths = |files: Vec<gio::File>| files.iter().filter_map(|file| Some(file.path()?.to_string_lossy().into_owned())).collect::<Vec<_>>();
    if event.a != 0 {
        picker.open_multiple(window_of(tab).as_ref(), Some(&withdrawable(tab, 0)), move |result| {
            let files = result.map(|files| files.iter::<gio::File>().flatten().collect()).unwrap_or_default();
            engine::answer_files(id, &paths(files));
        });
    } else {
        picker.open(window_of(tab).as_ref(), Some(&withdrawable(tab, 0)), move |result| engine::answer_files(id, &paths(result.into_iter().collect())));
    }
}

pub fn pick_color(tab: &Tab, event: Event) {
    let (view, id) = (event.view, event.id);
    let channel = |shift: i64| ((event.a >> shift) & 0xff) as f32 / 255.0;
    let color = gdk::RGBA::new(channel(16), channel(8), channel(0), 1.0);
    let picker = gtk::ColorDialog::builder().with_alpha(false).build();
    picker.choose_rgba(window_of(tab).as_ref(), Some(&color), Some(&withdrawable(tab, 1)), move |result| {
        let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
        let argb = result.as_ref().map_or(0, |c| 0xff00_0000 | byte(c.red()) << 16 | byte(c.green()) << 8 | byte(c.blue()));
        unsafe { ffi::gb_answer_color(view, id, result.is_ok(), argb) };
    });
}

pub fn pick_date(tab: &Tab, event: Event) {
    let id = event.id;
    let kind = event.text().to_owned();
    let value = event.s2.clone().unwrap_or_default();
    let dialog = dialog("Choose a Date", "", Some("_Cancel"), "_Choose");
    withdrawable(tab, 2).connect_cancelled_local(glib::clone!(#[weak] dialog, move |_| { dialog.close(); }));
    if kind != "date" && kind != "datetime-local" {
        // Times, weeks and months are typed in the form that pages use for them.
        let hint = match kind.as_str() { "time" => "15:30", "month" => "2027-01", _ => "2027-W01" };
        let entry = gtk::Entry::builder().text(&value).placeholder_text(hint).activates_default(true).build();
        dialog.set_heading(Some(match kind.as_str() { "time" => "Choose a Time", "month" => "Choose a Month", _ => "Choose a Week" }));
        dialog.set_extra_child(Some(&entry));
        dialog.set_focus(Some(&entry));
        present(tab, &dialog, move |response| engine::answer_prompt(id, (response == "ok").then(|| entry.text()).as_deref()));
        return;
    }
    let calendar = gtk::Calendar::new();
    let parts: Vec<i32> = value.get(..10).unwrap_or("").split('-').filter_map(|part| part.parse().ok()).collect();
    if let [year, month, day] = parts[..]
        && let Ok(date) = glib::DateTime::from_local(year, month, day, 0, 0, 0.0)
    {
        calendar.set_date(Some(&date));
    }
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&calendar);
    let time = (kind == "datetime-local").then(|| {
        let entry = gtk::Entry::builder().text(value.get(11..).unwrap_or("12:00")).placeholder_text("15:30").activates_default(true).build();
        content.append(&entry);
        entry
    });
    dialog.set_extra_child(Some(&content));
    present(tab, &dialog, move |response| {
        let date = calendar.date();
        let mut text = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day_of_month());
        if let Some(time) = &time {
            text += &format!("T{}", time.text());
        }
        engine::answer_prompt(id, (response == "ok").then_some(&*text));
    });
}

/// A part of the page, of which the engine told in pixels of the screen.
fn area(tab: &Tab, x: i64, y: i64, width: i64, height: i64) -> gdk::Rectangle {
    let scale = tab.page.scale();
    let place = |value: i64| (value as f64 / scale) as i32;
    gdk::Rectangle::new(place(x), place(y), place(width).max(1), place(height).max(1))
}

fn show_popover(tab: &Tab, popover: &gtk::Popover, x: i64, y: i64, width: i64, height: i64) {
    popover.set_parent(&tab.page);
    popover.set_pointing_to(Some(&area(tab, x, y, width, height)));
    tab.close_popover();
    tab.popover.replace(Some(popover.clone()));
    popover.connect_closed({
        let tab = tab.clone();
        move |popover| {
            tab.suggestions.borrow_mut().take_if(|current| current.popover == *popover);
            tab.popover.borrow_mut().take_if(|current| current == popover);
            // The menu item that closed the popover still has to run its action.
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        }
    });
    popover.popup();
}

/// A list below a text field, which can change with every letter that is typed.
pub struct Suggestions {
    popover: gtk::Popover,
    scroller: gtk::ScrolledWindow,
    question: Rc<Cell<u64>>,
}

pub fn select(tab: &Tab, event: Event) {
    let (view, id, suggests) = (event.view, event.id, event.x != 0.0);
    let items: Value = serde_json::from_str(event.text()).unwrap_or_default();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Browse).css_classes(["navigation-sidebar"]).build();
    let ids = Rc::new(std::cell::RefCell::new(Vec::<i64>::new()));
    let mut chosen = None;
    let mut add = |text: &str, id: i64, enabled: bool, selected: bool, class: &str| {
        let label = gtk::Label::builder().label(text).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(80).css_classes([class]).build();
        let row = gtk::ListBoxRow::builder().child(&label).focusable(!suggests).sensitive(enabled).selectable(id >= 0).activatable(id >= 0).build();
        list.append(&row);
        ids.borrow_mut().push(id);
        if selected {
            chosen = Some(row);
        }
    };
    let mut option = |item: &Value| {
        // GTK takes no text with the character that ends one in C.
        let label = item["label"].as_str().unwrap_or("").replace('\0', "");
        add(&label, item["id"].as_i64().unwrap_or(-1), !item["disabled"].as_bool().unwrap_or(false), item["selected"].as_bool().unwrap_or(false), "body");
    };
    let mut groups = Vec::new();
    for item in items.as_array().into_iter().flatten() {
        if let Some(children) = item["items"].as_array() {
            groups.push(item["group"].as_str().unwrap_or("").to_owned());
            option(&serde_json::json!({ "label": item["group"], "disabled": true }));
            children.iter().for_each(&mut option);
        } else if item["id"].is_i64() {
            option(item);
        }
    }
    if let Some(row) = &chosen {
        list.select_row(Some(row));
    }
    let tab_ = Rc::downgrade(&tab.0);
    list.connect_row_activated(move |_, row| {
        unsafe { ffi::gb_answer_select(view, id, ids.borrow()[row.index() as usize]) };
        if let Some(tab) = tab_.upgrade().map(Tab) {
            tab.close_popover();
        }
    });
    if suggests {
        return suggest(tab, &list, chosen, &event);
    }
    let popover = gtk::Popover::builder().child(&scroller(&list)).position(gtk::PositionType::Bottom).css_classes(["menu"]).build();
    popover.set_has_arrow(false);
    if let Some(row) = &chosen {
        row.grab_focus();
    }
    // This is no answer any more if there was one already.
    popover.connect_closed(move |_| unsafe { ffi::gb_answer_select(view, id, -1) });
    show_popover(tab, &popover, event.a, event.b, event.c, event.d);
}

fn scroller(list: &gtk::ListBox) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true)
        .propagate_natural_width(true).max_content_height(360).child(list).build()
}

/// Shows suggestions for a text field. The page keeps the keyboard for it, and chooses among them with the arrow keys itself.
fn suggest(tab: &Tab, list: &gtk::ListBox, chosen: Option<gtk::ListBoxRow>, event: &Event) {
    if list.first_child().is_none() {
        return tab.close_popover();
    }
    let show_chosen = |scroller: &gtk::ScrolledWindow| if let Some(row) = chosen {
        glib::idle_add_local_once(glib::clone!(#[weak] scroller, #[weak] list, move || if let Some(bounds) = row.compute_bounds(&list) {
            scroller.vadjustment().clamp_page(bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
        }));
    };
    let width = (event.c as f64 / tab.page.scale()) as i32;
    // Another popover for each letter would flicker.
    let shown = tab.suggestions.borrow().as_ref().map(|shown| (shown.popover.clone(), shown.scroller.clone(), shown.question.clone()));
    if let Some((popover, scroller, question)) = shown {
        question.set(event.id);
        scroller.set_child(Some(list));
        popover.set_pointing_to(Some(&area(tab, event.a, event.b, event.c, event.d)));
        popover.present();
        return show_chosen(&scroller);
    }
    let scroller = scroller(list);
    let popover = gtk::Popover::builder().child(&scroller).position(gtk::PositionType::Bottom).width_request(width.min(tab.page.width())).autohide(false).can_focus(false).css_classes(["menu", "page-suggestions"]).build();
    popover.set_has_arrow(false);
    let question = Rc::new(Cell::new(event.id));
    let left = tab.page.connect_has_focus_notify(glib::clone!(#[weak] popover, move |page| if !page.has_focus() { popover.popdown() }));
    let (page, view) = (tab.page.downgrade(), event.view);
    popover.connect_closed({ let (question, left) = (question.clone(), Cell::new(Some(left))); move |_| {
        unsafe { ffi::gb_answer_select(view, question.get(), -1) };
        if let Some((page, left)) = page.upgrade().zip(left.take()) {
            page.disconnect(left);
        }
    } });
    address_panels::close_with_clicks(&popover, &tab.page, |_, _, _| false);
    show_popover(tab, &popover, event.a, event.b, event.c, event.d);
    show_chosen(&scroller);
    tab.suggestions.replace(Some(Suggestions { popover, scroller, question }));
}

/// Where text that was selected on a page leads, if all of it is the address of a website.
fn selected_address(text: &str) -> Option<String> {
    let text = text.trim();
    let has_scheme = text.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("https://")) || text.get(..7).is_some_and(|start| start.eq_ignore_ascii_case("http://"));
    // Without a scheme, it may also be an e-mail address or a number such as 3.14.
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let is_number = host.chars().all(|c| c.is_ascii_digit() || c == '.') && host.split('.').count() != 4;
    if text.contains(char::is_whitespace) || !has_scheme && (host.contains('@') || !host.contains('.') || is_number) {
        return None;
    }
    // A page must not lead to files or to pages of the browser this way.
    engine::url_from_input(text).filter(|url| url.starts_with("https://") || url.starts_with("http://"))
}

/// The engine has looked for a link to the text that is selected, which can take until the menu is open.
pub fn highlight_arrived(tab: &Tab, event: Event) {
    if let Some(action) = &*tab.highlight_action.borrow() {
        action.set_enabled(event.s1.is_some());
    }
    tab.highlight.replace(event.s1);
}

/// Whether media is a file of its own. A page can also put it together from parts, or name a list of them.
fn is_file(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    (path.starts_with("https://") || path.starts_with("http://")) && !path.ends_with(".m3u8") && !path.ends_with(".mpd")
}

/// How fast media plays, for its menu.
fn speed_row(view: u64, speed: f64) -> gtk::Box {
    let row = gtk::Box::builder().spacing(12).margin_start(34).margin_end(12).build();
    let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.25, 4.0, 0.25);
    slider.set_value(speed);
    slider.set_hexpand(true);
    slider.set_width_request(130);
    slider.update_property(&[gtk::accessible::Property::Label("Speed")]);
    let text = |speed: f64| format!("{speed:.2}×");
    let value = gtk::Label::builder().label(text(speed)).width_chars(5).xalign(1.0).css_classes(["dim-label", "numeric"]).build();
    row.append(&gtk::Label::new(Some("Speed")));
    row.append(&slider);
    row.append(&value);
    let last = Cell::new(speed);
    slider.connect_value_changed(move |slider| {
        let speed = (slider.value() * 4.0).round() / 4.0;
        if last.replace(speed) != speed {
            value.set_label(&text(speed));
            unsafe { ffi::gb_view_menu_media_speed(view, speed) };
        }
    });
    row
}

pub fn context_menu(tab: &Tab, event: Event) {
    let view = event.view;
    let flags = event.c;
    let actions = gio::SimpleActionGroup::new();
    let menu = gio::Menu::new();
    let section = |entries: Vec<(&str, &str, bool, Box<dyn Fn()>)>| {
        let section = gio::Menu::new();
        for (name, label, enabled, run) in entries {
            let action = gio::SimpleAction::new(name, None);
            action.set_enabled(enabled);
            action.connect_activate(move |_, _| run());
            actions.add_action(&action);
            section.append(Some(label), Some(&format!("page.{name}")));
        }
        menu.append_section(None, &section);
    };
    if let Some((word, guesses)) = tab.spelling.take() {
        let correct = |what: i32, text: &str| -> Box<dyn Fn()> {
            let text = engine::c(text);
            Box::new(move || unsafe { ffi::gb_view_correct(view, what, text.as_ptr()) })
        };
        let labels: Vec<_> = guesses.lines().enumerate().map(|(index, guess)| (format!("guess-{index}"), guess.replace('_', "__"), guess)).collect();
        if labels.is_empty() {
            section(vec![("no-guess", "No Suggestions", false, Box::new(|| {}))]);
        } else {
            section(labels.iter().map(|(name, label, guess)| (name.as_str(), label.as_str(), true, correct(0, guess))).collect());
        }
        section(vec![("ignore-word", "I_gnore Word", true, correct(1, &word)), ("learn-word", "Add to _Dictionary", true, correct(2, &word))]);
    }
    let edit = |edit: i32| -> Box<dyn Fn()> { Box::new(move || unsafe { ffi::gb_view_edit(view, edit) }) };
    let follow = |how: i32| -> Box<dyn Fn()> { Box::new(move || unsafe { ffi::gb_view_follow_menu_link(view, how) }) };
    let show = |how: i32| -> Box<dyn Fn()> { Box::new(move || unsafe { ffi::gb_view_follow_menu_media(view, how) }) };
    let copy = |text: &str| -> Box<dyn Fn()> {
        let (text, page) = (text.to_owned(), tab.page.clone());
        Box::new(move || page.clipboard().set_text(&text))
    };
    let save = |url: &str, save: Box<dyn Fn()>| -> Box<dyn Fn()> {
        let url = url.to_owned();
        Box::new(move || {
            app::ask_for_next_download(&url);
            save();
        })
    };
    let open = |url: &str| -> Box<dyn Fn()> {
        let (url, tab) = (url.to_owned(), tab.clone());
        Box::new(move || app::open_beside(&tab, &url, false))
    };
    let window = |action: &'static str| -> Box<dyn Fn()> {
        let page = tab.page.clone();
        Box::new(move || { let _ = page.activate_action(action, None); })
    };

    if flags & engine::MENU_LINK != 0 {
        let link = event.text();
        section(vec![
            ("link-tab", "Open Link in New _Tab", true, follow(1)),
            ("link-window", "Open Link in New _Window", true, follow(2)),
            ("link-private", "Open Link in _Incognito Window", true, follow(3)),
        ]);
        section(vec![("copy-link", "_Copy Link", true, copy(link)), ("save-link", "_Save Link As…", true, save(link, follow(4)))]);
    }
    if flags & engine::MENU_MEDIA != 0 {
        let has = |flag: i64| flags & flag != 0;
        let turn = |what: i32| -> Box<dyn Fn()> { Box::new(move || unsafe { ffi::gb_view_menu_media(view, what) }) };
        section(vec![
            ("play", if has(engine::MENU_PLAYS) { "_Pause" } else { "_Play" }, true, turn(0)),
            ("mute", if has(engine::MENU_MUTED) { "Un_mute" } else { "_Mute" }, true, turn(1)),
            ("controls", if has(engine::MENU_CONTROLS) { "Hide _Controls" } else { "Show _Controls" }, true, turn(2)),
        ]);
        let more = gio::Menu::new();
        let repeat = gio::SimpleAction::new_stateful("loop", None, &has(engine::MENU_LOOPS).to_variant());
        repeat.connect_activate(move |_, _| unsafe { ffi::gb_view_menu_media(view, 3) });
        actions.add_action(&repeat);
        more.append(Some("_Loop"), Some("page.loop"));
        if has(engine::MENU_SPEED) {
            let place = gio::MenuItem::new(None, None);
            place.set_attribute_value("custom", Some(&"speed".to_variant()));
            more.append_item(&place);
        }
        menu.append_section(None, &more);
        if has(engine::MENU_VIDEO) {
            let mut windows: Vec<(&str, &str, bool, Box<dyn Fn()>)> = Vec::new();
            if has(engine::MENU_IS_PICTURE) || has(engine::MENU_CAN_BE_PICTURE) {
                windows.push(("picture", if has(engine::MENU_IS_PICTURE) { "Exit Pict_ure in Picture" } else { "Pict_ure in Picture" }, true, turn(5)));
            }
            windows.push(("video-fullscreen", if has(engine::MENU_FILLS_SCREEN) { "Exit _Fullscreen" } else { "_Fullscreen" }, true, turn(4)));
            section(windows);
        }
        if let Some(source) = event.s2.as_deref() {
            let (open_label, here_label, save_label, copy_label) = if has(engine::MENU_VIDEO) {
                ("Open Video in New _Tab", "_Open Video", "_Save Video As…", "Copy Video _Address")
            } else {
                ("Open Audio in New _Tab", "_Open Audio", "_Save Audio As…", "Copy Audio _Address")
            };
            section(vec![
                ("open-media", open_label, true, show(1)),
                ("open-media-here", here_label, true, show(0)),
                ("save-media", save_label, is_file(source), save(source, show(4))),
                ("copy-address", copy_label, true, copy(source)),
            ]);
        }
    } else if let Some(source) = event.s2.as_deref() {
        section(vec![
            ("open-image", "Open _Image in New Tab", true, open(source)),
            ("open-image-here", "Open Ima_ge", true, show(0)),
            ("save-image", "Save I_mage As…", true, save(source, show(4))),
            ("copy-image", "Cop_y Image", flags & engine::MENU_IMAGE_COPY != 0, edit(7)),
            ("copy-address", "Copy Image _Address", true, copy(source)),
        ]);
    }
    let selection = event.s3.clone().filter(|text| !text.trim().is_empty());
    if flags & engine::MENU_EDITABLE != 0 {
        section(vec![
            ("undo", "_Undo", flags & engine::MENU_CAN_UNDO != 0, edit(0)),
            ("redo", "_Redo", flags & engine::MENU_CAN_REDO != 0, edit(1)),
        ]);
        section(vec![
            ("cut", "Cu_t", selection.is_some(), edit(2)),
            ("copy", "_Copy", selection.is_some(), edit(3)),
            ("paste", "_Paste", true, edit(4)),
            ("select-all", "Select _All", true, edit(6)),
        ]);
    } else if let Some(text) = &selection {
        // An underscore would mark the letter for the keyboard.
        let short = |most: usize| {
            let short: String = text.trim().chars().take(most).collect();
            format!("{}{}", short.replace('_', "__"), if text.trim().chars().count() > most { "…" } else { "" })
        };
        let (name, label, run) = match selected_address(text) {
            Some(url) => {
                let tab = tab.clone();
                let go: Box<dyn Fn()> = Box::new(move || app::open_beside(&tab, &url, true));
                ("go", format!("_Go to {}", short(48)), go)
            }
            None => ("search", format!("Search {} for “{}”", store::search_engine().name, short(24)), open(&store::search_url(text))),
        };
        section(vec![("copy", "_Copy", true, edit(3)), (name, &label, true, run)]);
    } else if flags & (engine::MENU_LINK | engine::MENU_IMAGE | engine::MENU_MEDIA) == 0 && !tab.is_popup {
        section(vec![
            ("back", "_Back", tab.has(engine::CAN_GO_BACK), window("win.back")),
            ("forward", "_Forward", tab.has(engine::CAN_GO_FORWARD), window("win.forward")),
            ("reload", "_Reload", true, window("win.reload")),
        ]);
        section(vec![
            ("select-all", "Select _All", true, edit(6)),
            ("bookmark", "_Bookmark Page", !store::is_bookmarked(&tab.url.borrow()), window("win.bookmark")),
            ("screenshot", "_Take Screenshot…", true, window("win.screenshot")),
            ("source", "_View Source", true, edit(9)),
        ]);
    }
    if flags & engine::MENU_HIGHLIGHT != 0 {
        let link = tab.highlight.take();
        let (page, weak) = (tab.page.clone(), std::rc::Rc::downgrade(&tab.0));
        section(vec![("copy-highlight", "Copy Link to _Highlight", link.is_some(), Box::new(move || {
            if let Some(link) = weak.upgrade().and_then(|tab| tab.highlight.take()) {
                page.clipboard().set_text(&link);
            }
        }))]);
        tab.highlight.replace(link);
        tab.highlight_action.replace(actions.lookup_action("copy-highlight").and_downcast());
    }
    if flags & engine::MENU_INSPECT != 0 && store::flag("developer-tools", false) {
        section(vec![("inspect", "Ins_pect Element", true, edit(8))]);
    }

    if flags & engine::MENU_EXTENSIONS != 0 {
        let items = engine::take(unsafe { ffi::gb_extension_menu(view) }).unwrap_or_default();
        extensions::add_menu_items(&menu, &actions, "page", view, &items, true);
    }
    if menu.n_items() == 0 {
        return;
    }

    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    if flags & engine::MENU_SPEED != 0 {
        popover.add_child(&speed_row(view, event.x), "speed");
    }
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_position(gtk::PositionType::Bottom);
    popover.insert_action_group("page", Some(&actions));
    show_popover(tab, popover.upcast_ref(), event.a, event.b, 1, 1);
}

/// The folder for downloads, which is made if it is missing. The engine declines all downloads without it.
pub fn downloads_folder() -> std::path::PathBuf {
    let folder = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"));
    let _ = std::fs::create_dir_all(&folder);
    folder
}

/// A name for what is at an address that ends with a slash, for which the engine has none. That is nearly always a page.
fn name_of_folder(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let (_, path) = path.split_once("://").filter(|(scheme, _)| ["http", "https"].contains(scheme))?;
    if path.contains('/') && !path.ends_with('/') {
        return None;
    }
    let last = path.trim_end_matches('/').rsplit('/').next().filter(|last| !last.is_empty())?;
    let last = glib::Uri::unescape_string(last, None).map_or_else(|| last.to_owned(), Into::into);
    Some(format!("{}.html", last.replace('/', "_")))
}

/// Decides where a download goes. The user is asked if it is one to save from the address given.
pub fn download_path(event: Event, asked: Option<String>) {
    use std::{cell::RefCell, collections::HashSet, path::{Path, PathBuf}};
    thread_local!(static TAKEN: RefCell<HashSet<PathBuf>> = RefCell::default());
    let id = event.id;
    // The name comes from the site, so only its last part counts, and it cannot make a hidden file.
    let name = Path::new(event.text()).file_name().map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
        .filter(|name| !name.is_empty()).unwrap_or_else(|| "download".into());
    let name = asked.as_deref().and_then(name_of_folder).unwrap_or(name);
    let folder = downloads_folder();
    if asked.is_some() || store::flag("ask-download", false) {
        let picker = gtk::FileDialog::builder().title("Save As").initial_name(&name).initial_folder(&gio::File::for_path(&folder)).build();
        let window = app::active_window().map(|window| window.window.clone());
        picker.save(window.as_ref(), gio::Cancellable::NONE, move |result| {
            engine::answer_download_path(id, result.ok().and_then(|file| file.path()).as_deref());
        });
        return;
    }
    let (stem, suffix) = match name.rfind('.').filter(|at| *at > 0) {
        Some(at) => name.split_at(at),
        None => (name.as_str(), ""),
    };
    let path = TAKEN.with_borrow_mut(|taken| {
        let path = (0..).map(|n| folder.join(if n == 0 { name.clone() } else { format!("{stem} ({n}){suffix}") }))
            .find(|path| !path.exists() && !taken.contains(path)).unwrap();
        taken.insert(path.clone());
        path
    });
    engine::answer_download_path(id, Some(&path));
}

/// How the page got here, and the way to what its site may do.
pub fn security(window: &Window, tab: &Tab) {
    let url = tab.url.borrow().clone();
    let local = glib::Uri::parse(&url, glib::UriFlags::PARSE_RELAXED).ok().and_then(|uri| uri.host()).is_some_and(|host| crate::location::is_local(&host));
    // The engine does not say how it checked a certificate, so this only tells what the address does.
    let (heading, body) = if local {
        ("Page From This Computer", "This page comes from a server on this computer, not over the network.")
    } else if url.starts_with("https:") {
        ("Encrypted Address", "Pages at this address are sent over an encrypted connection. This does not say whether the site itself can be trusted.")
    } else if url.starts_with("http:") {
        ("Connection Not Secure", "The connection to this site is not encrypted, so others on the network can read or change what you send and see.")
    } else {
        ("Local Page", "This page did not come over the network.")
    };
    let dialog = adw::AlertDialog::builder().heading(heading).body(body).default_response("close").close_response("close").build();
    dialog.add_responses(&[("permissions", "_Permissions…"), ("close", "_Close")]);
    let window_of_dialog = window.downgrade();
    dialog.connect_response(Some("permissions"), move |_, _| if let Some(window) = window_of_dialog.upgrade() {
        window.add_tab(None, true).load("about:settings");
    });
    dialog.present(Some(&window.window));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_what_has_no_name() {
        let name = |url| name_of_folder(url).unwrap_or_default();
        assert_eq!(name("https://example.com/r/Urdu/a_post/?share=1/2"), "a_post.html");
        assert_eq!(name("https://example.com/"), "example.com.html");
        assert_eq!(name("https://example.com/a%20b%2Fc/"), "a b_c.html");
        assert_eq!(name("https://example.com/film.mp4?x=/"), "");
        assert_eq!(name("blob:https://example.com/1234"), "");
    }

    #[test]
    fn knows_files() {
        assert!(is_file("https://example.com/film.mp4?a=1"));
        assert!(!is_file("https://example.com/list.M3U8?a=1"));
        assert!(!is_file("blob:https://example.com/1234"));
    }
}
