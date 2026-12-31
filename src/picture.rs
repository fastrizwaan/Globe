// SPDX-License-Identifier: GPL-3.0-or-later
//! The small windows that show a video of a page next to everything else (Picture in Picture).
//!
//! The page in such a window, with its controls, is made by the engine. The window itself has no title bar. It is moved by
//! dragging the video, and GTK lets the user resize it at its edges.
use crate::{app, engine::Event, ffi, tab::Tab, window::Window};
use gtk::{gdk, glib, prelude::*};
use std::{cell::{Cell, RefCell}, rc::Rc};

const SMALLEST: i32 = 160;

struct Picture {
    view: u64,
    /// The page that the video belongs to.
    owner: u64,
    tab: Tab,
    window: gtk::Window,
    /// Whether the page leaves the press that it got last to the window, once it has said so.
    lets_move: Cell<bool>,
}
thread_local!(static PICTURES: RefCell<Vec<Rc<Picture>>> = RefCell::default());

fn find(view: u64) -> Option<Rc<Picture>> {
    PICTURES.with_borrow(|pictures| pictures.iter().find(|picture| picture.view == view).cloned())
}
pub fn tab(view: u64) -> Option<Tab> {
    find(view).map(|picture| picture.tab.clone())
}
/// Tells the engine, which stops the video, or lets it go on in its page. The window is only gone once the engine says so.
fn leave(picture: &Picture, goes_on: bool) {
    picture.window.set_visible(false);
    unsafe { ffi::gb_picture_closed(picture.view, goes_on) };
}

/// The size for a window as wide as asked, if the screen has room for it.
fn size_for(video: (i64, i64), width: i32, screen: (i32, i32)) -> (i32, i32) {
    let shape = video.0.max(1) as f64 / video.1.max(1) as f64;
    let most = (screen.0 as f64 * 0.8).min(screen.1 as f64 * 0.8 * shape);
    let least = (SMALLEST as f64).max(SMALLEST as f64 * shape);
    let width = (width as f64).min(most).max(least);
    (width.round() as i32, (width / shape).round() as i32)
}
fn screen_of(widget: &impl IsA<gtk::Widget>) -> (i32, i32) {
    let monitor = widget.root().and_then(|root| WidgetExt::display(&root).monitor_at_surface(&root.surface()?)).map(|monitor| monitor.geometry());
    monitor.map_or((1280, 800), |monitor| (monitor.width(), monitor.height()))
}

pub fn open(event: Event) {
    let (view, owner) = (event.id, event.view);
    let Some(source) = app::tab_with_view(owner) else { return unsafe { ffi::gb_picture_closed(view, false) } };
    let screen = screen_of(&source.root);
    let (width, height) = size_for((event.a, event.b), screen.0 / 4, screen);
    let tab = Tab::new_popup(source.private);
    tab.root.set_halign(gtk::Align::Fill);
    tab.stack.set_hhomogeneous(true);
    tab.stack.set_vhomogeneous(true);
    let window = gtk::Window::builder().title("Picture in Picture").child(&tab.root).default_width(width).default_height(height)
        .width_request(SMALLEST).css_classes(["picture-window"]).build();
    // With a title bar of its own, even an empty one, a window has edges to resize it.
    window.set_titlebar(Some(&gtk::Box::builder().visible(false).build()));
    let picture = Rc::new(Picture { view, owner, tab: tab.clone(), window: window.clone(), lets_move: Cell::default() });
    window.connect_close_request(move |_| {
        if let Some(picture) = find(view) {
            leave(&picture, false);
        }
        glib::Propagation::Stop
    });
    let resized = move |window: &gtk::Window| {
        let (width, height) = window.default_size();
        unsafe { ffi::gb_picture_resized(view, width, height) };
    };
    window.connect_default_width_notify(resized);
    window.connect_default_height_notify(resized);

    let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).propagation_phase(gtk::PropagationPhase::Capture).build();
    let weak = Rc::downgrade(&picture);
    drag.connect_drag_begin(glib::clone!(#[strong] weak, move |_, _, _| if let Some(picture) = weak.upgrade() {
        picture.lets_move.set(false);
    }));
    drag.connect_drag_update(move |gesture, x, y| {
        let Some(picture) = weak.upgrade().filter(|picture| picture.lets_move.get()) else { return };
        let (Some((left, top)), Some(device)) = (gesture.start_point(), gesture.current_event_device()) else { return };
        if x.hypot(y) < 8.0 {
            return;
        }
        let Some(surface) = picture.window.surface().and_downcast::<gdk::Toplevel>() else { return };
        picture.lets_move.set(false);
        // The page never gets the end of this press.
        picture.tab.page.cancel_press();
        surface.begin_move(&device, gdk::BUTTON_PRIMARY as i32, left + x, top + y, gesture.current_event_time());
        gesture.reset();
    });
    window.add_controller(drag);

    PICTURES.with_borrow_mut(|pictures| pictures.push(picture));
    unsafe { ffi::gb_picture_adopt(view, source.private, source.page.scale()) };
    tab.adopt(view);
    // The page keeps the keyboard, if the desktop lets it.
    window.set_visible(true);
}

/// The page was pressed, and has it for itself if it says so, as its controls do.
pub fn pressed(event: Event) {
    if let Some(picture) = find(event.view) {
        picture.lets_move.set(event.a == 0);
    }
}

pub fn control(event: Event) {
    let Some(picture) = find(event.view) else { return };
    let back = event.a != 0;
    if back && let Some(tab) = app::tab_with_view(picture.owner) && let Some(window) = Window::of(&tab.root) {
        window.show_tab(&tab);
        window.present();
    }
    leave(&picture, back);
}

pub fn hide(event: Event) {
    if let Some(picture) = find(event.view) {
        picture.window.set_visible(false);
    }
}

/// The video has another shape now.
pub fn reshape(event: Event) {
    let Some(picture) = find(event.view) else { return };
    let (width, height) = size_for((event.a, event.b), picture.window.width().max(SMALLEST), screen_of(&picture.window));
    picture.window.set_default_size(width, height);
}

pub fn close(event: Event) {
    let picture = PICTURES.with_borrow_mut(|pictures| pictures.iter().position(|picture| picture.view == event.view).map(|index| pictures.remove(index)));
    let Some(picture) = picture else { return unsafe { ffi::gb_picture_refuse(event.view) } };
    picture.tab.close_popover();
    // This may have been called by something in it.
    glib::idle_add_local_once(move || {
        picture.tab.page.detach();
        picture.window.destroy();
    });
}

/// Before the application ends.
pub fn close_all() {
    for picture in PICTURES.take() {
        picture.window.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::size_for;

    #[test]
    fn windows_have_the_shape_of_the_video() {
        assert_eq!(size_for((1920, 1080), 480, (1920, 1080)), (480, 270));
        assert_eq!(size_for((1080, 1920), 480, (1920, 1080)), (480, 853));
        assert_eq!(size_for((1080, 1920), 900, (1920, 1080)), (486, 864));
        assert_eq!(size_for((1920, 1080), 10, (1920, 1080)), (284, 160));
    }
}
