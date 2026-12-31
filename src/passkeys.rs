// SPDX-License-Identifier: GPL-3.0-or-later
//! What the engine asks as a page wants a passkey: which one, a security key or a phone, and a PIN.
//!
//! The engine keeps the passkeys, and speaks with security keys and phones. A step ends with an answer, or with the engine
//! no longer waiting for one.
use crate::{dialogs, engine::{self, Event, Kind}, ffi, tab::Tab};
use adw::prelude::*;
use gtk::{gdk, glib};

/// The step that is on the screen.
pub struct Step {
    question: u64,
    place: Place,
    /// The code for a phone, and what is said instead once it is of no more use.
    phone: Option<(gtk::Widget, gtk::Label)>,
}
enum Place {
    Dialog(adw::AlertDialog),
    /// Beside the page, in which the user goes on typing.
    Offer(gtk::Widget),
}

// WebView::PasskeyChoiceKind
const ACCOUNT_OR_SECURITY_KEY: i64 = 1;
const ACCOUNT_FOR_FORM_CONTROL: i64 = 2;
const AUTHENTICATOR: i64 = 3;
const OTHER_WAYS_TO_SIGN_IN: i64 = 4;
const OTHER_WAYS_TO_CREATE: i64 = 5;
const PASSKEYS_NOT_READ: i64 = 6;

// WebView::PinPromptReason
const SECURITY_KEY_REQUIRED: i64 = 0;
const SECURITY_KEY_WRONG: i64 = 1;
const NEW_BROWSER_PIN: i64 = 2;
const BROWSER_PIN_WRONG: i64 = 4;
/// The fewest characters of a PIN: of a security key, and of a new one for Globe.
const SHORTEST_PINS: (usize, usize) = (4, 6);

pub fn handle(tab: &Tab, event: Event) {
    match event.kind {
        Kind::PasskeyChoice => choose(tab, event),
        Kind::SecurityKey => touch_key(tab, event),
        Kind::PhonePrompt => show_phone_state(tab, event.a),
        Kind::Pin => ask_pin(tab, event),
        Kind::PasskeyMessage => tell(tab, event),
        _ => dismiss(tab, event.id),
    }
}

/// Ends the step with a question, or any.
fn dismiss(tab: &Tab, question: u64) {
    let step = tab.passkey.borrow_mut().take_if(|step| question == 0 || step.question == question);
    match step.map(|step| step.place) {
        Some(Place::Dialog(dialog)) => dialog.force_close(),
        Some(Place::Offer(offer)) => tab.root.remove_overlay(&offer),
        None => {}
    }
}

/// Shows a step in place of the one before.
fn present(tab: &Tab, question: u64, dialog: &adw::AlertDialog, phone: Option<(gtk::Widget, gtk::Label)>, answer: impl Fn(&str) + 'static) {
    dismiss(tab, 0);
    let weak = std::rc::Rc::downgrade(&tab.0);
    dialogs::present(tab, dialog, move |response| {
        if let Some(tab) = weak.upgrade() {
            tab.passkey.borrow_mut().take_if(|step| step.question == question);
        }
        answer(response);
    });
    tab.passkey.replace(Some(Step { question, place: Place::Dialog(dialog.clone()), phone }));
}

fn heading(creates: bool, site: &str) -> String {
    if creates { format!("Create a Passkey for {site}") } else { format!("Sign In to {site}") }
}

fn choose(tab: &Tab, event: Event) {
    let (question, kind, site) = (event.id, event.a, event.text());
    let names: Vec<String> = serde_json::from_str(event.s2.as_deref().unwrap_or("[]")).unwrap_or_default();
    let answer = move |index: i64| unsafe { ffi::gb_answer_passkey_choice(question, index) };
    if names.is_empty() {
        let text = "Passkeys from other browsers are not available in Globe. Sign in another way, then create a passkey here.";
        let dialog = dialogs::dialog(&format!("No Passkey for {site}"), text, None, "_OK");
        return present(tab, question, &dialog, None, move |_| answer(-1));
    }
    if kind == ACCOUNT_FOR_FORM_CONTROL {
        return offer(tab, question, site, &names);
    }
    let creates = kind == AUTHENTICATOR || kind == OTHER_WAYS_TO_CREATE;
    let other_ways = [OTHER_WAYS_TO_SIGN_IN, OTHER_WAYS_TO_CREATE, PASSKEYS_NOT_READ].contains(&kind);
    let body = match kind {
        PASSKEYS_NOT_READ => "Globe could not read your passkeys. The keyring that keeps them can be locked.",
        _ if other_ways => "Globe could not confirm that it is you.",
        _ if creates => "Choose where to keep the passkey.",
        _ => "Choose a passkey to sign in with.",
    };
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    for (index, name) in names.iter().enumerate() {
        let is_key = if creates || other_ways { index > 0 } else { kind == ACCOUNT_OR_SECURITY_KEY && index + 1 == names.len() };
        let icon = if is_key { "auth-smartcard-symbolic" } else if creates || other_ways { "dialog-password-symbolic" } else { "avatar-default-symbolic" };
        let row = adw::ActionRow::builder().use_markup(false).title_lines(1).activatable(true).tooltip_text(name).build();
        row.set_title(name);
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        list.append(&row);
    }
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(280).child(&list).build();

    let dialog = adw::AlertDialog::new(Some(&heading(creates, site)), Some(body));
    dialog.add_response("cancel", "_Cancel");
    dialog.set_close_response("cancel");
    dialog.set_extra_child(Some(&scroll));
    dialog.set_focus(list.row_at_index(0).as_ref());
    list.connect_row_activated(glib::clone!(#[weak] dialog, move |_, row| {
        answer(row.index() as i64);
        dialog.close();
    }));
    // This comes too late if there was an answer.
    present(tab, question, &dialog, None, move |_| answer(-1));
}

/// Shows the passkeys for a field beside the page. A click there leaves the focus in the page, which may ask again each time
/// that its field gets the focus, and so would withdraw what was just chosen.
fn offer(tab: &Tab, question: u64, site: &str, names: &[String]) {
    dismiss(tab, 0);
    let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["card", "passkey-offer"]).build();
    let top = gtk::Box::builder().spacing(6).build();
    top.append(&gtk::Label::builder().label(heading(false, site)).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::Middle).css_classes(["heading"]).build());
    let leave = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close").focus_on_click(false).css_classes(["flat", "circular"]).build();
    top.append(&leave);
    card.append(&top);
    let weak = std::rc::Rc::downgrade(&tab.0);
    let done = move |index: i64| {
        unsafe { ffi::gb_answer_passkey_choice(question, index) };
        // Something in it is in use right now.
        let weak = weak.clone();
        glib::idle_add_local_once(move || if let Some(tab) = weak.upgrade().map(Tab) { dismiss(&tab, question) });
    };
    leave.connect_clicked({ let done = done.clone(); move |_| done(-1) });
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for (index, name) in names.iter().enumerate() {
        let content = gtk::Box::builder().spacing(9).build();
        content.append(&gtk::Image::from_icon_name("avatar-default-symbolic"));
        content.append(&gtk::Label::builder().label(name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
        let button = gtk::Button::builder().child(&content).tooltip_text(name).focus_on_click(false).css_classes(["flat"]).build();
        button.connect_clicked({ let done = done.clone(); move |_| done(index as i64) });
        list.append(&button);
    }
    card.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(280).child(&list).build());
    tab.root.add_overlay(&card);
    tab.passkey.replace(Some(Step { question, place: Place::Offer(card.upcast()), phone: None }));
}

/// A picture of a code, if its parts make a square that one can have. A reader needs some space around it.
fn code_texture(parts: &[u8]) -> Option<gdk::Texture> {
    const SPACE: usize = 4;
    let side = (21..=177).step_by(4).find(|side| side * side == parts.len())?;
    let whole = side + 2 * SPACE;
    let mut pixels = vec![255u8; whole * whole * 3];
    for (at, _) in parts.iter().enumerate().filter(|(_, part)| **part != 0) {
        let pixel = ((at / side + SPACE) * whole + at % side + SPACE) * 3;
        pixels[pixel..pixel + 3].fill(0);
    }
    Some(gdk::MemoryTexture::new(whole as i32, whole as i32, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_owned(pixels), whole * 3).upcast())
}

mod code {
    use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

    /// Shows a code with sharp edges.
    #[derive(Default)]
    pub struct Code(pub std::cell::RefCell<Option<gdk::Texture>>);
    #[glib::object_subclass]
    impl ObjectSubclass for Code {
        const NAME: &'static str = "GlobePhoneCode";
        type Type = super::Code;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for Code {}
    impl WidgetImpl for Code {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if let Some(texture) = &*self.0.borrow() {
                snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Nearest, &graphene::Rect::new(0.0, 0.0, self.obj().width() as f32, self.obj().height() as f32));
            }
        }
    }
}
glib::wrapper! {
    pub struct Code(ObjectSubclass<code::Code>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn touch_key(tab: &Tab, event: Event) {
    let question = event.id;
    let texture = event.data.as_deref().and_then(code_texture);
    let body = if texture.is_some() { "Scan this code with the camera of your phone, or connect your security key and touch it." } else { "Connect your security key and touch it." };
    let dialog = adw::AlertDialog::new(Some(&heading(event.a != 0, event.text())), Some(body));
    dialog.add_response("cancel", "_Cancel");
    dialog.set_close_response("cancel");
    let phone = texture.map(|texture| {
        // Each part of the code is as large as the others.
        let size = (208 / texture.width()).max(1) * texture.width();
        let code: Code = glib::Object::builder().property("width-request", size).property("height-request", size).property("halign", gtk::Align::Center).build();
        gtk::subclass::prelude::ObjectSubclassIsExt::imp(&code).0.replace(Some(texture));
        code.update_property(&[gtk::accessible::Property::Label("Code to scan with your phone")]);
        let state = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).visible(false).build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&code);
        content.append(&state);
        dialog.set_extra_child(Some(&content));
        (code.upcast(), state)
    });
    if phone.is_none() {
        dialog.set_extra_child(Some(&adw::Spinner::builder().width_request(48).height_request(48).halign(gtk::Align::Center).build()));
    }
    present(tab, question, &dialog, phone, move |_| unsafe { ffi::gb_answer_alert(question) });
}

fn show_phone_state(tab: &Tab, state: i64) {
    if let Some(Step { phone: Some((code, label)), .. }) = &*tab.passkey.borrow() {
        let text = match state {
            1 => "Turn on Bluetooth on this computer to use your phone.",
            2 => "Allow Globe to use Bluetooth in the settings of this computer to use your phone.",
            3 => "This computer has no Bluetooth, so it cannot use your phone.",
            4 => "Connecting to your phone…",
            5 => "Continue on your phone.",
            _ => "",
        };
        // One that was scanned is of no use to another phone.
        code.set_visible(text.is_empty());
        label.set_visible(!text.is_empty());
        label.set_label(text);
    }
}

fn is_pin(pin: &str, again: Option<&str>, reason: i64) -> bool {
    let shortest = match reason {
        SECURITY_KEY_REQUIRED | SECURITY_KEY_WRONG => SHORTEST_PINS.0,
        NEW_BROWSER_PIN => SHORTEST_PINS.1,
        _ => 1,
    };
    pin.chars().count() >= shortest && again.is_none_or(|again| again == pin)
}

fn ask_pin(tab: &Tab, event: Event) {
    let (question, reason, site) = (event.id, event.a, event.text());
    let (title, body) = match reason {
        SECURITY_KEY_REQUIRED | SECURITY_KEY_WRONG => ("Enter the PIN of Your Security Key", format!("Your security key needs its PIN for {site}.")),
        NEW_BROWSER_PIN => ("Choose a PIN for Your Passkeys", format!("Globe asks for this PIN each time you use a passkey that it keeps. Use at least {} characters. If you forget the PIN, those passkeys are lost.", SHORTEST_PINS.1)),
        _ => ("Enter the PIN of Your Passkeys", format!("Globe needs the PIN of your passkeys for {site}.")),
    };
    let dialog = dialogs::dialog(title, &body, Some("_Cancel"), "C_ontinue");
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("ok", false);
    let field = |title: &str| adw::PasswordEntryRow::builder().title(title).activates_default(true).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let pin = field("PIN");
    list.append(&pin);
    // Nobody could use the passkeys with one that was mistyped.
    let again = (reason == NEW_BROWSER_PIN).then(|| field("PIN Again"));
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    content.append(&list);
    if let Some(again) = &again {
        list.append(again);
    }
    if reason == SECURITY_KEY_WRONG || reason == BROWSER_PIN_WRONG {
        let more = if reason == BROWSER_PIN_WRONG { " If you forgot the PIN, remove your passkeys in the engine settings to choose a new one." } else { "" };
        content.append(&gtk::Label::builder().label(format!("That PIN was not correct. Try again.{more}")).wrap(true).xalign(0.0).css_classes(["error"]).build());
    }
    for row in [Some(&pin), again.as_ref()].into_iter().flatten() {
        let (pin, again) = (pin.downgrade(), again.as_ref().map(|again| again.downgrade()));
        row.connect_changed(glib::clone!(#[weak] dialog, move |_| if let Some(pin) = pin.upgrade() {
            let again = again.as_ref().and_then(|again| again.upgrade()).map(|again| again.text());
            dialog.set_response_enabled("ok", is_pin(&pin.text(), again.as_deref(), reason));
        }));
    }
    dialog.set_extra_child(Some(&content));
    dialog.set_focus(Some(&pin));
    present(tab, question, &dialog, None, move |response| {
        let given = pin.text();
        // They stay there no longer than they are needed.
        pin.set_text("");
        if let Some(again) = &again {
            again.set_text("");
        }
        engine::answer_pin(question, (response == "ok").then_some(&given));
    });
}

fn tell(tab: &Tab, event: Event) {
    let site = event.text();
    let has_one = format!("It has a passkey for your account on {site}, so it needs no other.");
    let (title, body) = match event.a {
        0 => (format!("No Passkey for {site} on This Security Key"), "Sign in another way, or use the security key that has your passkey for this site.".to_owned()),
        1 => ("This Security Key Already Has Your Passkey".to_owned(), has_one),
        2 => ("This Security Key Takes No More PINs".to_owned(), "Remove the key and connect it again to try once more. After too many wrong PINs, a key must be reset before it works again.".to_owned()),
        3 => (format!("This Security Key Cannot Do What {site} Asks For"), String::new()),
        4 => (format!("No Passkey for {site} on This Phone"), "Sign in another way, or use the device that has your passkey for this site.".to_owned()),
        5 => ("This Phone Already Has Your Passkey".to_owned(), has_one),
        6 => (format!("This Phone Cannot Do What {site} Asks For"), String::new()),
        _ => ("The Passkey Could Not Be Used".to_owned(), String::new()),
    };
    present(tab, 0, &dialogs::dialog(&title, &body, None, "_OK"), None, |_| ());
}

#[cfg(test)]
mod tests {
    use super::is_pin;

    #[test]
    fn pins_are_long_enough() {
        for (pin, again, reason, fine) in [("1234", None, 0, true), ("123", None, 1, false), ("123456", Some("123456"), 2, true), ("123456", Some("123457"), 2, false), ("12345", Some("12345"), 2, false), ("1", None, 3, true), ("", None, 4, false)] {
            assert_eq!(is_pin(pin, again, reason), fine, "{pin} for {reason}");
        }
    }
}
