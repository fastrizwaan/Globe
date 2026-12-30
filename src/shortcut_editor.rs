// SPDX-License-Identifier: GPL-3.0-or-later
//! The page of the preferences on which shortcuts can be changed.
use crate::shortcuts::{self, Action};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::{cell::RefCell, rc::Rc};

/// What shows the shortcuts of an action, and gives it its usual ones back.
struct Row {
    action: &'static Action,
    keys: gtk::Box,
    reset: gtk::Button,
}

type Rows = Rc<RefCell<Vec<Row>>>;

/// Every row may change along with another one, as a shortcut only belongs to one action.
fn refresh(rows: &Rows) {
    for row in rows.borrow().iter() {
        while let Some(child) = row.keys.first_child() {
            row.keys.remove(&child);
        }
        let keys = shortcuts::keys_of(row.action.name);
        if keys.is_empty() {
            row.keys.append(&gtk::Label::builder().label("None").css_classes(["dim-label"]).build());
        }
        for key in keys {
            row.keys.append(&adw::ShortcutLabel::new(&key));
        }
        row.reset.set_visible(shortcuts::is_custom(row.action));
    }
}

fn label(shortcut: &str) -> String {
    gtk::accelerator_parse(shortcut).map(|(key, modifiers)| gtk::accelerator_get_label(key, modifiers).to_string()).unwrap_or_default()
}

pub fn page() -> adw::NavigationPage {
    let rows: Rows = Default::default();
    let page = adw::PreferencesPage::new();
    for (title, actions) in shortcuts::SECTIONS {
        let group = adw::PreferencesGroup::builder().title(*title).build();
        for action in actions.iter().filter(|action| !shortcuts::is_fixed(action)) {
            let row = adw::ActionRow::builder().title(action.title).activatable(true).build();
            let keys = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
            let reset = gtk::Button::builder().icon_name("edit-undo-symbolic").tooltip_text("Usual Shortcut").valign(gtk::Align::Center).css_classes(["flat"]).build();
            row.add_suffix(&keys);
            row.add_suffix(&reset);
            // The page owns what these belong to, and the rows are gone once it is.
            let weak = Rc::downgrade(&rows);
            reset.connect_clicked(move |_| if let Some(rows) = weak.upgrade() {
                shortcuts::change(action, None);
                refresh(&rows);
            });
            let weak = Rc::downgrade(&rows);
            row.connect_activated(move |row| if let Some(rows) = weak.upgrade() { ask(row, action, rows) });
            group.add(&row);
            rows.borrow_mut().push(Row { action, keys, reset });
        }
        page.add(&group);
    }
    let file = adw::PreferencesGroup::builder().description(format!("To use the same shortcuts on another computer, copy this file:\n{}", glib::markup_escape_text(&shortcuts::file().to_string_lossy()))).build();
    let all = adw::ButtonRow::builder().title("Reset All").build();
    all.add_css_class("destructive-action");
    file.add(&all);
    page.add(&file);
    refresh(&rows);

    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&adw::HeaderBar::new());
    let result = adw::NavigationPage::builder().title("Keyboard Shortcuts").child(&view).build();
    all.connect_activated(move |_| {
        shortcuts::reset_all();
        refresh(&rows);
    });
    result
}

/// Waits for the keys that an action is to have.
fn ask(parent: &adw::ActionRow, action: &'static Action, rows: Rows) {
    const HINT: &str = "Press the new keys, together with Ctrl, Alt or Super.";
    let dialog = adw::AlertDialog::new(Some(action.title), Some(HINT));
    let shown = gtk::Label::builder().label("…").css_classes(["title-2"]).build();
    // Otherwise the button to cancel has the focus. A label does not take it.
    let place = adw::Bin::builder().focusable(true).child(&shown).build();
    dialog.set_extra_child(Some(&place));
    dialog.set_focus(Some(&place));
    dialog.add_responses(&[("cancel", "_Cancel"), ("none", "_No Shortcut"), ("add", "_Add"), ("set", "_Set")]);
    dialog.set_response_appearance("set", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("add", false);
    dialog.set_response_enabled("set", false);
    dialog.set_close_response("cancel");
    let pressed: Rc<RefCell<Option<String>>> = Default::default();
    let give = Rc::new(glib::clone!(#[strong] pressed, move |response: &str| {
        let mut wanted = if response == "add" { shortcuts::keys_of(action.name) } else { Vec::new() };
        match response {
            "add" | "set" => wanted.extend(pressed.take()),
            "none" => {}
            _ => return,
        }
        shortcuts::change(action, Some(wanted));
        refresh(&rows);
    }));

    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(glib::clone!(#[weak] dialog, #[weak] shown, #[weak] place, #[strong] pressed, #[strong] give, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, state| {
        let Some(shortcut) = shortcuts::as_shortcut(key, state) else {
            if [gdk::Key::Return, gdk::Key::KP_Enter].contains(&key) && place.has_focus() && pressed.borrow().is_some() {
                give("set");
                dialog.close();
                return glib::Propagation::Stop;
            }
            // The buttons still work with the keyboard, and a letter by itself is no shortcut.
            let typed = key.to_unicode().is_some_and(|character| !character.is_control() && character != ' ');
            return if typed { glib::Propagation::Stop } else { glib::Propagation::Proceed };
        };
        shown.set_label(&label(&shortcut));
        let user = shortcuts::user_of(&shortcut);
        dialog.set_body(&match user {
            Some(other) if other.name != action.name => format!("These keys are for “{}” now, which will lose them.", other.title),
            _ => HINT.into(),
        });
        let new = user.is_none_or(|user| user.name != action.name);
        dialog.set_response_enabled("add", new && !shortcuts::keys_of(action.name).is_empty());
        dialog.set_response_enabled("set", true);
        pressed.replace(Some(shortcut));
        glib::Propagation::Stop
    }));
    dialog.add_controller(keys);
    dialog.connect_response(None, move |_, response| give(response));
    dialog.connect_map(|_| shortcuts::pause(true));
    dialog.connect_unmap(|_| shortcuts::pause(false));
    dialog.present(Some(parent));
}
