// SPDX-License-Identifier: GPL-3.0-or-later
//! The sidebars of extensions, which are pages of theirs beside the tabs of a window. A narrow window shows one instead of its tab.
use crate::{app, engine::Event, extensions, ffi, store, tab::Tab, window::Window};
use gtk::{glib, prelude::*};
use std::{cell::{Cell, RefCell}, rc::Rc};

const WIDTH: i64 = 320;
const LEAST_WIDTH: i32 = 200;

struct Panel {
    view: u64,
    extension: String,
    window: u64,
    tab: Tab,
    root: adw::Clamp,
    icon: gtk::Image,
    title: gtk::Label,
    /// The engine wants it to be seen.
    shown: Cell<bool>,
}

thread_local! {
    static PANELS: RefCell<Vec<Rc<Panel>>> = const { RefCell::new(Vec::new()) };
}

fn panels() -> Vec<Rc<Panel>> {
    PANELS.with_borrow(Clone::clone)
}
fn panel(view: u64) -> Option<Rc<Panel>> {
    panels().into_iter().find(|panel| panel.view == view)
}
pub fn tab(view: u64) -> Option<Tab> {
    panel(view).map(|panel| panel.tab.clone())
}

pub fn open(event: Event) {
    let (view, key) = (event.id, event.a as u64);
    let Some(window) = app::windows().into_iter().find(|window| window.key() == key && !window.closing.get()) else {
        return unsafe { ffi::gb_view_destroy(view) };
    };
    let tab = Tab::new_panel(window.private);
    let icon = gtk::Image::builder().pixel_size(16).build();
    let title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading"]).build();
    let leave = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close").css_classes(["flat", "circular"]).build();
    leave.connect_clicked(move |_| close(view));
    let header = gtk::Box::builder().spacing(9).css_classes(["side-panel-header"]).build();
    header.append(&icon);
    header.append(&title);
    header.append(&leave);
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    content.append(&header);
    tab.root.set_vexpand(true);
    content.append(&tab.root);
    let handle = gtk::Separator::builder().orientation(gtk::Orientation::Vertical).css_classes(["side-panel-handle"]).build();
    handle.set_cursor_from_name(Some("col-resize"));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.append(&handle);
    row.append(&content);
    // This keeps a page from being as wide as it likes.
    let root = adw::Clamp::builder().child(&row).unit(adw::LengthUnit::Px).css_classes(["side-panel"]).build();

    let drag = gtk::GestureDrag::new();
    let start = Rc::new(Cell::new((0, 0.0)));
    // The handle moves along with the pointer, so only a place in the window tells how far that went.
    let pointer = |drag: &gtk::GestureDrag| drag.current_event().and_then(|event| event.position()).map(|position| position.0);
    drag.connect_drag_begin(glib::clone!(#[weak] root, #[strong] start, move |drag, _, _| {
        drag.set_state(gtk::EventSequenceState::Claimed);
        start.set((root.width(), pointer(drag).unwrap_or(0.0)));
    }));
    drag.connect_drag_update(glib::clone!(#[weak] root, #[strong] start, move |drag, _, _| if let (Some(window), Some(x)) = (Window::of(&root), pointer(drag)) {
        let way = if root.direction() == gtk::TextDirection::Rtl { x - start.get().1 } else { start.get().1 - x };
        store::set("side-panel-width", start.get().0 as i64 + way as i64);
        arrange(&window);
    }));
    handle.add_controller(drag);

    unsafe { ffi::gb_popup_adopt(view, window.private, window.scale()) };
    window.side_place.append(&root);
    PANELS.with_borrow_mut(|panels| panels.push(Rc::new(Panel { view, extension: event.text().to_owned(), window: key, tab: tab.clone(), root, icon, title, shown: Cell::new(true) })));
    tab.adopt(view);
    show(view, true);
    unsafe { ffi::gb_sidebar_opened(view) };
}

pub fn show(view: u64, visible: bool) {
    let Some(panel) = panel(view) else { return };
    // There is room for one.
    if visible {
        panels().iter().filter(|other| other.window == panel.window).for_each(|other| other.shown.set(false));
    }
    panel.shown.set(visible);
    if let Some(window) = Window::of(&panel.root) {
        update(&window);
        arrange(&window);
    }
}

pub fn close(view: u64) {
    let Some(panel) = panel(view) else { return };
    PANELS.with_borrow_mut(|panels| panels.retain(|other| other.view != view));
    let window = Window::of(&panel.root);
    let focused = panel.root.focus_child().is_some();
    panel.tab.close_popover();
    // This may be called by something in it.
    glib::idle_add_local_once(move || {
        panel.tab.page.detach();
        if let Some(window) = window {
            window.side_place.remove(&panel.root);
            arrange(&window);
            if let Some(tab) = window.current().filter(|_| focused) {
                tab.focus();
            }
        }
    });
}
/// The window goes away, and its panels with it.
pub fn close_all(window: &Window) {
    let key = window.key();
    for panel in panels().iter().filter(|panel| panel.window == key) {
        close(panel.view);
    }
}

/// Names the panels as the extensions want it for the tab that is shown.
pub fn update(window: &Window) {
    let key = window.key();
    for panel in panels().iter().filter(|panel| panel.window == key) {
        let (title, icon) = extensions::sidebar_face(window, &panel.extension);
        panel.title.set_text(&title);
        panel.title.set_tooltip_text(Some(&title));
        match icon {
            Some(icon) => panel.icon.set_paintable(Some(&icon)),
            None => panel.icon.set_icon_name(Some(extensions::ICON)),
        }
    }
}

/// Gives the panel that is shown its place.
pub fn arrange(window: &Window) {
    let key = window.key();
    let narrow = window.is_narrow();
    // The page of a tab that fills the screen has all of it.
    let hidden = window.window.is_fullscreen() && window.current().is_some_and(|tab| tab.page.fills_screen());
    let mut covered = false;
    for panel in panels().iter().filter(|panel| panel.window == key) {
        let seen = panel.shown.get() && !hidden;
        covered |= seen && narrow;
        let most = (window.window.width() / 2).max(LEAST_WIDTH);
        let width = (store::number("side-panel-width", WIDTH) as i32).clamp(LEAST_WIDTH, most);
        panel.root.set_width_request(if narrow { -1 } else { width });
        panel.root.set_maximum_size(if narrow { 10000 } else { width });
        panel.root.set_tightening_threshold(if narrow { 10000 } else { width });
        panel.root.set_hexpand(narrow);
        panel.root.set_visible(seen);
    }
    window.toasts.set_visible(!covered);
}
