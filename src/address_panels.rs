// SPDX-License-Identifier: GPL-3.0-or-later
//! What the buttons at the end of the address open, except in the style of GNOME: the zoom level, and the bookmark of the page.
use crate::{library, shortcuts, start_page, store::{self, Page}, window::Window};
use adw::prelude::*;
use gtk::{gdk, glib, pango};
use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

const PICTURE_WIDTH: i32 = 120;
/// How long the zoom level is shown after it was changed with the keyboard or the wheel.
const SHORTLY: Duration = Duration::from_millis(1800);

fn panel(button: &gtk::Button, content: &impl IsA<gtk::Widget>, class: &str) -> gtk::Popover {
    let popover = gtk::Popover::builder().child(content).has_arrow(false).position(gtk::PositionType::Bottom).halign(gtk::Align::End).css_classes(["address-panel", class]).build();
    popover.set_offset(0, 4);
    popover.set_parent(button);
    close_outside(&popover, button);
    shortcuts::add_unused_to(&popover);
    button.connect_destroy(glib::clone!(#[weak] popover, move |_| if popover.parent().is_some() { popover.unparent() }));
    popover
}

/// Closes a popover with a click outside of it, or once the focus is elsewhere. GTK would do so by itself, but the desktop
/// has to agree to that, and often does not after a shortcut that went to the page first: it closes the popover at once.
fn close_outside(popover: &gtk::Popover, button: &gtk::Button) {
    popover.set_autohide(false);
    // The button closes it as well.
    close_with_clicks(popover, button, |button, x, y| button.root().and_then(|root| button.compute_bounds(&root)).is_some_and(|bounds| bounds.contains_point(&gtk::graphene::Point::new(x, y))));
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(glib::clone!(#[weak] popover, move |_| {
        // While another window is in front, this one keeps its focus.
        if popover.root().and_then(|root| root.focus()).is_some_and(|focus| !focus.is_ancestor(&popover)) {
            popover.popdown();
        }
    }));
    popover.add_controller(focus);
}

/// Closes a popover of a widget with a click anywhere else in the window, except where this says that it stays.
pub fn close_with_clicks<W: IsA<gtk::Widget> + glib::clone::Downgrade<Weak = glib::WeakRef<W>>>(popover: &gtk::Popover, of: &W, stays: impl Fn(&W, f32, f32) -> bool + 'static) {
    let clicks = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
    clicks.connect_pressed(glib::clone!(#[weak] popover, #[weak] of, move |clicks, _, x, y| {
        let outside = of.root().is_some_and(|root| clicks.current_event().and_then(|event| event.surface()) == root.surface());
        if outside && !stays(&of, x as f32, y as f32) {
            popover.popdown();
        }
    }));
    popover.connect_map(glib::clone!(#[strong] clicks, move |popover| if let Some(root) = popover.root() { root.add_controller(clicks.clone()) }));
    popover.connect_unmap(move |_| if let Some(root) = clicks.widget() { root.remove_controller(&clicks) });
}

/// Gives the focus back to the page, unless something else has it by now.
fn focus_page(popover: &gtk::Popover) {
    let Some(window) = Window::of(popover) else { return };
    let focus = gtk::prelude::GtkWindowExt::focus(&window.window);
    if focus.is_none_or(|focus| focus.is_ancestor(popover)) && let Some(tab) = window.current() {
        tab.focus();
    }
}

pub struct ZoomPanel {
    pub popover: gtk::Popover,
    /// Whether it was opened with the button, so that it stays.
    stays: Rc<Cell<bool>>,
    first: gtk::Button,
    level: gtk::Label,
    timer: Rc<RefCell<Option<glib::SourceId>>>,
}

impl ZoomPanel {
    pub fn new(button: &gtk::Button) -> Self {
        let level = gtk::Label::builder().label("100%").xalign(0.0).hexpand(true).css_classes(["numeric"]).build();
        let part = |tooltip: &str, action: &str| gtk::Button::builder().tooltip_text(tooltip).action_name(action).valign(gtk::Align::Center).build();
        let (less, more, reset) = (part("Zoom Out", "win.zoom-out"), part("Zoom In", "win.zoom-in"), part("Reset Zoom", "win.zoom-reset"));
        for (round, icon) in [(&less, "list-remove-symbolic"), (&more, "list-add-symbolic")] {
            round.set_icon_name(icon);
            round.add_css_class("flat");
            round.add_css_class("circular");
        }
        reset.set_label("Reset");
        reset.add_css_class("reset");
        let content = gtk::Box::builder().spacing(6).width_request(236).build();
        content.append(&level);
        [&less, &more, &reset].into_iter().for_each(|part| content.append(part));
        let popover = panel(button, &content, "zoom-panel");
        let timer: Rc<RefCell<Option<glib::SourceId>>> = Default::default();
        let stays: Rc<Cell<bool>> = Default::default();
        popover.connect_closed({ let (timer, stays) = (timer.clone(), stays.clone()); move |popover| {
            if let Some(timer) = timer.take() {
                timer.remove();
            }
            if stays.replace(false) {
                focus_page(popover);
            }
        } });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[weak] popover, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            popover.popdown();
            glib::Propagation::Stop
        }));
        popover.add_controller(keys);
        Self { popover, stays, first: less, level, timer }
    }

    pub fn set_level(&self, zoom: f64) {
        self.level.set_label(&format!("{:.0}%", zoom * 100.0));
    }

    fn stop_timer(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }

    /// Opens until something else is clicked, or closes again.
    pub fn toggle(&self) {
        if self.stays.get() {
            return self.popover.popdown();
        }
        self.stop_timer();
        self.stays.set(true);
        self.popover.set_can_focus(true);
        self.popover.popup();
        self.first.grab_focus();
    }

    /// Tells the new level for a moment, and leaves the focus where it is.
    pub fn show_shortly(&self) {
        if self.stays.get() {
            return;
        }
        self.stop_timer();
        if !self.popover.is_visible() {
            self.popover.set_can_focus(false);
            self.popover.popup();
        }
        let (popover, own) = (self.popover.downgrade(), Rc::downgrade(&self.timer));
        self.timer.replace(Some(glib::timeout_add_local(SHORTLY, move || {
            let Some(popover) = popover.upgrade() else { return glib::ControlFlow::Break };
            // It stays while the pointer is on it.
            if popover.state_flags().contains(gtk::StateFlags::PRELIGHT) {
                return glib::ControlFlow::Continue;
            }
            // This is the timer, which ends here by itself.
            if let Some(own) = own.upgrade() {
                own.take();
            }
            popover.popdown();
            glib::ControlFlow::Break
        })));
    }
}

/// The bookmark of the page, to be changed. What was changed is kept when this closes, except with Escape, which also takes
/// a new bookmark away again.
pub fn show_bookmark(star: &gtk::Button, page: Page, new: bool) -> gtk::Popover {
    let picture = adw::Bin::builder().child(&start_page::icon(&page.url, 24)).width_request(PICTURE_WIDTH).height_request(PICTURE_WIDTH * 5 / 8)
        .valign(gtk::Align::Start).overflow(gtk::Overflow::Hidden).css_classes(["bookmark-picture"]).build();

    let title = gtk::Label::builder().label(if new { "Bookmark added" } else { "Edit bookmark" }).xalign(0.0).hexpand(true).css_classes(["heading"]).build();
    let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close").css_classes(["flat", "circular"]).build();
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&title);
    top.append(&close);

    let name = gtk::Entry::builder().text(&page.title).hexpand(true).build();
    let (before, folders) = (store::folder(&page.url), store::folders());
    let mut choices = vec!["Bookmarks"];
    choices.extend(folders.iter().map(String::as_str));
    choices.push("New Folder…");
    let place = before.as_ref().and_then(|before| folders.iter().position(|folder| folder == before)).map_or(0, |place| place + 1);
    let folder = gtk::DropDown::builder().model(&gtk::StringList::new(&choices)).selected(place as u32).build();
    shortcuts::keep_from(&name);
    let new_folder = gtk::Entry::builder().placeholder_text("Name of the new folder").visible(false).build();
    shortcuts::keep_from(&new_folder);
    let fields = gtk::Grid::builder().row_spacing(9).column_spacing(12).build();
    for (row, (text, field)) in [("Name", name.upcast_ref::<gtk::Widget>()), ("Folder", folder.upcast_ref())].into_iter().enumerate() {
        let label = gtk::Label::builder().label(text).xalign(0.0).ellipsize(pango::EllipsizeMode::End).mnemonic_widget(field).build();
        fields.attach(&label, 0, row as i32, 1, 1);
        fields.attach(field, 1, row as i32, 1, 1);
    }
    fields.attach(&new_folder, 1, 2, 1, 1);

    let (remove, done) = (gtk::Button::builder().label("Remove").build(), gtk::Button::builder().label("Done").build());
    done.add_css_class("suggested-action");
    let buttons = gtk::Box::builder().spacing(9).halign(gtk::Align::End).margin_top(6).build();
    buttons.append(&remove);
    buttons.append(&done);

    let side = gtk::Box::new(gtk::Orientation::Vertical, 9);
    [top.upcast_ref::<gtk::Widget>(), fields.upcast_ref(), buttons.upcast_ref()].into_iter().for_each(|part| side.append(part));
    let content = gtk::Box::builder().spacing(24).width_request(410).build();
    content.append(&side);
    side.set_hexpand(true);
    // Otherwise a picture would take the width that it has.
    let picture_place = adw::Clamp::builder().maximum_size(PICTURE_WIDTH).tightening_threshold(PICTURE_WIDTH).child(&picture).build();
    content.prepend(&picture_place);
    let popover = panel(star, &content, "bookmark-panel");
    start_page::load_pictures(vec![(page.url.clone(), picture.downgrade())], PICTURE_WIDTH);

    let last = choices.len() as u32 - 1;
    folder.connect_selected_notify(glib::clone!(#[weak] new_folder, move |folder| {
        new_folder.set_visible(folder.selected() == last);
        if folder.selected() == last {
            new_folder.grab_focus();
        }
    }));
    for button in [&close, &done] {
        button.connect_clicked(glib::clone!(#[weak] popover, move |_| popover.popdown()));
    }
    for entry in [&name, &new_folder] {
        entry.connect_activate(glib::clone!(#[weak] popover, move |_| popover.popdown()));
    }
    #[derive(Clone, Copy, PartialEq)]
    enum End { Keep, Cancel, Remove }
    let end = Rc::new(Cell::new(End::Keep));
    remove.connect_clicked(glib::clone!(#[weak] popover, #[strong] end, move |_| {
        end.set(End::Remove);
        popover.popdown();
    }));
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(#[weak] popover, #[strong] end, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
        if key != gdk::Key::Escape {
            return glib::Propagation::Proceed;
        }
        end.set(End::Cancel);
        popover.popdown();
        glib::Propagation::Stop
    }));
    popover.add_controller(keys);
    let first = name.clone();
    popover.connect_closed(move |popover| {
        focus_page(popover);
        if let Some(star) = popover.parent() {
            star.set_has_tooltip(true);
        }
        let url = &page.url;
        // It may have been removed elsewhere in the meantime.
        if store::is_bookmarked(url) {
            match end.get() {
                End::Remove => store::set_bookmark(url, None),
                End::Cancel if new => store::set_bookmark(url, None),
                End::Cancel => {}
                End::Keep => {
                    let title = name.text().trim().to_owned();
                    if title != page.title {
                        store::change_bookmark(url, Page { url: url.clone(), title });
                    }
                    let chosen = match folder.selected() {
                        0 => None,
                        place if place == last => Some(new_folder.text().trim().to_owned()).filter(|name| !name.is_empty()).or_else(|| before.clone()),
                        place => folders.get(place as usize - 1).cloned(),
                    };
                    if chosen != before {
                        store::set_folder(url, chosen);
                    }
                }
            }
            library::bookmarks_changed();
        }
        // Not while it is still closing.
        glib::idle_add_local_once(glib::clone!(#[weak] popover, move || if popover.parent().is_some() { popover.unparent() }));
    });
    popover.popup();
    first.grab_focus();
    // GTK would show it above the panel.
    star.set_has_tooltip(false);
    popover
}
