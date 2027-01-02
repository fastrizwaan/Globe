// SPDX-License-Identifier: GPL-3.0-or-later
//! Drags of tabs from one window to another, where libadwaita alone is not enough.
//!
//! While a tab is dragged it is in no window, and libadwaita lets nobody click on a page or close a tab until the drag is
//! over. When the button is released before the desktop has started the drag, then the desktop ignores it and never says
//! that it is over, so that Globe could neither be used nor closed any more. Such a drag is noticed here, as there are
//! events of the pointer without its button, and gets canceled.
//!
//! In the layout of Chrome there also is room next to the tabs, and a window has a tab bar when it only has one tab. Both are
//! not in the plan of libadwaita: a tab can't be dropped there, and a single tab can't be dragged.
use crate::{app, window::Window};
use adw::prelude::*;
use gtk::{gdk, glib, glib::translate::FromGlibPtrNone, graphene};
use std::{cell::{Cell, RefCell}, time::{Duration, Instant}};

/// For what the desktop has yet to say about a drag, once its button is released.
const PATIENCE: Duration = Duration::from_millis(400);
/// How far a single tab has to be dragged out of the bar, as with the others.
const THRESHOLD: f64 = 32.0;

/// A drag that left its window so short ago was over it in the end.
const JUST_LEFT: Duration = Duration::from_millis(150);

type Constructed = unsafe extern "C" fn(*mut glib::gobject_ffi::GObject);
thread_local! {
    static CONSTRUCTED: Cell<Option<Constructed>> = const { Cell::new(None) };
    /// The drag that is not over yet.
    static DRAG: RefCell<glib::WeakRef<gdk::Drag>> = RefCell::new(glib::WeakRef::new());
    static DROPPED: Cell<bool> = const { Cell::new(false) };
    /// Since when it is not over a window.
    static LEFT: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Where the tab goes when the drag is over.
    static TARGET: RefCell<Option<Window>> = const { RefCell::new(None) };
    /// The tab that was dragged last.
    static MOVING: RefCell<glib::WeakRef<adw::TabPage>> = RefCell::new(glib::WeakRef::new());
    static PRIVATE: Cell<bool> = const { Cell::new(false) };
    static CHECKING: Cell<bool> = const { Cell::new(false) };
}

/// libadwaita keeps its drags to itself, so this notes every one as it is made. To be called before the first of them.
pub fn init() {
    unsafe extern "C" fn constructed(object: *mut glib::gobject_ffi::GObject) {
        if let Some(original) = CONSTRUCTED.get() {
            unsafe { original(object) };
        }
        note(unsafe { gdk::Drag::from_glib_none(object.cast::<gdk::ffi::GdkDrag>()) });
    }
    // The classes for the kinds of desktops copy this when they are made, and stay for as long as the program runs.
    unsafe {
        let class = glib::gobject_ffi::g_type_class_ref(gdk::ffi::gdk_drag_get_type()).cast::<glib::gobject_ffi::GObjectClass>();
        CONSTRUCTED.set((*class).constructed.replace(constructed));
    }
}

fn note(drag: gdk::Drag) {
    DROPPED.set(false);
    LEFT.set(None);
    TARGET.take();
    drag.connect_drop_performed(|_| DROPPED.set(true));
    drag.connect_cancel(|drag, _| over(drag));
    drag.connect_dnd_finished(over);
    DRAG.replace(drag.downgrade());
}
fn over(drag: &gdk::Drag) {
    if current().as_ref() == Some(drag) {
        DRAG.take();
        // The gestures of the bars did not hear that the button was released. The next drag of a tab would move the window.
        glib::idle_add_local_once(|| if current().is_none() {
            app::windows().iter().for_each(|window| end_gestures(window.bar.upcast_ref()));
        });
    }
}

/// Ends the drags within a tab bar.
fn end_gestures(widget: &gtk::Widget) {
    if widget.css_name() == "tabbox" {
        for gesture in widget.observe_controllers().iter::<glib::Object>().flatten().filter_map(|controller| controller.downcast::<gtk::GestureSingle>().ok()) {
            gesture.reset();
        }
        return;
    }
    std::iter::successors(widget.first_child(), |child| child.next_sibling()).for_each(|child| end_gestures(&child));
}

fn current() -> Option<gdk::Drag> {
    DRAG.with_borrow(|drag| drag.upgrade())
}

/// Whether the drag that is over now ended outside of all windows. Wayland gives the same reason wherever that was, and tells the
/// window that the drag leaves it just before.
pub fn ended_outside() -> bool {
    !DROPPED.get() && LEFT.get().is_some_and(|left| left.elapsed() > JUST_LEFT)
}

/// Whether libadwaita drags a tab.
fn is_tab(drag: &gdk::Drag) -> bool {
    unsafe { drag.data::<()>("adw-tab-bar-drag-origin").is_some() }
}

/// The pointer does something in this window without its button.
fn pointer_is_free(window: &Window, in_strip: bool) {
    let Some(drag) = current().filter(|drag| !DROPPED.get() && is_tab(drag)) else { return };
    TARGET.replace(in_strip.then(|| window.clone()));
    if CHECKING.replace(true) {
        return;
    }
    glib::timeout_add_local_once(PATIENCE, move || {
        CHECKING.set(false);
        if DROPPED.get() || current().as_ref() != Some(&drag) {
            return;
        }
        let target = TARGET.take();
        // This puts the tab back to where it was.
        drag.emit_by_name::<()>("cancel", &[&gdk::DragCancelReason::Error]);
        if let (Some(target), Some(page)) = (target, MOVING.with_borrow(|page| page.upgrade())) {
            put(&page, &target);
        }
    });
}

/// To be told of every page that leaves a window without being closed.
pub fn detached(page: &adw::TabPage, private: bool) {
    PRIVATE.set(private);
    MOVING.replace(page.downgrade());
}

pub fn window_of(page: &adw::TabPage) -> Option<Window> {
    app::windows().into_iter().find(|window| (0..window.tabs.n_pages()).any(|index| window.tabs.nth_page(index) == *page))
}
/// Puts a tab after the others of a window.
fn put(page: &adw::TabPage, target: &Window) {
    if let (Some(from), Some(tab)) = (window_of(page), app::tab_with_root(&page.child())) && from.private == target.private {
        from.move_tab(&tab, target, i32::MAX);
        target.tabs.set_selected_page(page);
        target.window.present();
    }
}

pub fn watch(window: &Window, strip: &gtk::Box, bar: &adw::TabBar) {
    let events = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let (this, root) = (window.weak(), strip.downgrade());
    events.connect_event(move |_, event| {
        let free = match event.event_type() {
            gdk::EventType::ButtonRelease => event.downcast_ref::<gdk::ButtonEvent>().is_some_and(|event| event.button() == gdk::BUTTON_PRIMARY),
            gdk::EventType::MotionNotify | gdk::EventType::EnterNotify => !event.modifier_state().contains(gdk::ModifierType::BUTTON1_MASK),
            _ => false,
        };
        if free && current().is_some() && let (Some(window), Some(strip)) = (this(), root.upgrade()) {
            pointer_is_free(&window, event.event_type() != gdk::EventType::ButtonRelease && is_over(&strip, event));
        }
        glib::Propagation::Proceed
    });
    window.window.add_controller(events);
    let over = gtk::DropControllerMotion::new();
    over.connect_enter(|_, _, _| LEFT.set(None));
    over.connect_leave(|_| LEFT.set(Some(Instant::now())));
    window.window.add_controller(over);

    // GTK does not ask further when the first place that takes tabs refuses one, as the tabs do with a single tab, and the
    // pages with all of them. So this has to be asked before these, but not where the tabs show the place for a tab.
    // Incognito tabs do not go to other windows, nor the other way around, which is refused in the end.
    let private = window.private;
    bar.add_controller(target(window, gtk::PropagationPhase::Capture, move |drag| !is_tab(drag) || PRIVATE.get() != private));
    strip.add_controller(target(window, gtk::PropagationPhase::Bubble, |_| true));
    window.tabs.add_controller(target(window, gtk::PropagationPhase::Capture, |_| true));
    drag_single(bar);
}

/// Takes tabs for a window.
fn target(window: &Window, phase: gtk::PropagationPhase, takes: impl Fn(&gdk::Drag) -> bool + 'static) -> gtk::DropTarget {
    let drop = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).propagation_phase(phase).build();
    drop.set_types(&[adw::TabPage::static_type()]);
    drop.connect_accept(move |target, drop| drop.drag().is_some_and(|drag| takes(&drag)) && target.formats().is_some_and(|formats| formats.match_(&drop.formats())));
    let this = window.weak();
    drop.connect_drop(move |target, value, _, _| {
        let (Some(window), Ok(page)) = (this(), value.get::<adw::TabPage>()) else { return false };
        let on_page = target.widget().is_some_and(|widget| widget.is::<adw::TabView>());
        // libadwaita puts it back where it was when nobody takes it. A single tab has not left its window.
        let tries = Cell::new(50);
        glib::timeout_add_local(Duration::from_millis(20), move || {
            tries.set(tries.get() - 1);
            match window_of(&page) {
                Some(from) if !window.tabs.is_transferring_page() => if !on_page || from != window { put(&page, &window) },
                _ if tries.get() > 0 => return glib::ControlFlow::Continue,
                _ => {}
            }
            glib::ControlFlow::Break
        });
        false
    });
    drop
}

fn is_over(strip: &gtk::Box, event: &gdk::Event) -> bool {
    strip.is_mapped() && event.surface() == strip.native().and_then(|native| native.surface())
        && position(strip, event).is_some_and(|(x, y)| strip.contains(x, y))
}

/// Lets the only tab of a window be dragged to another window.
fn drag_single(bar: &adw::TabBar) {
    // The gestures of libadwaita would take the events from another gesture.
    let events = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let pressed = Cell::new(None);
    events.connect_event(move |events, event| {
        let Some(bar) = events.widget().and_downcast::<adw::TabBar>() else { return glib::Propagation::Proceed };
        match event.event_type() {
            gdk::EventType::ButtonPress => {
                let primary = event.downcast_ref::<gdk::ButtonEvent>().is_some_and(|event| event.button() == gdk::BUTTON_PRIMARY) && !event.triggers_context_menu();
                pressed.set(position(&bar, event).filter(|_| primary));
            }
            gdk::EventType::MotionNotify if event.modifier_state().contains(gdk::ModifierType::BUTTON1_MASK) => {
                if let (Some(from), Some((x, y))) = (pressed.get(), position(&bar, event)) {
                    let out = x < -THRESHOLD || y < -THRESHOLD || x > bar.width() as f64 + THRESHOLD || y > bar.height() as f64 + THRESHOLD;
                    if out && begin_single(&bar, from, event).is_some() {
                        pressed.set(None);
                        return glib::Propagation::Stop;
                    }
                }
            }
            gdk::EventType::ButtonRelease => pressed.set(None),
            _ => {}
        }
        glib::Propagation::Proceed
    });
    bar.add_controller(events);
}

/// Where the pointer is in a widget.
fn position(widget: &impl IsA<gtk::Widget>, event: &gdk::Event) -> Option<(f64, f64)> {
    let native = widget.native()?;
    let ((x, y), (left, top)) = (event.position()?, native.surface_transform());
    let point = native.compute_point(widget, &graphene::Point::new((x - left) as f32, (y - top) as f32))?;
    Some((point.x() as f64, point.y() as f64))
}

fn begin_single(bar: &adw::TabBar, (x, y): (f64, f64), event: &gdk::Event) -> Option<()> {
    let view = bar.view().filter(|view| view.n_pages() == 1 && !view.is_transferring_page() && app::windows().len() > 1)?;
    let tab = std::iter::successors(bar.pick(x, y, gtk::PickFlags::DEFAULT), |widget| widget.parent()).find(|widget| widget.css_name() == "tab")?;
    // Otherwise libadwaita would go on moving the tab within the bar, also when it is in another window already.
    end_gestures(bar.upcast_ref());
    let content = gdk::ContentProvider::for_value(&view.nth_page(0).to_value());
    let drag = gdk::Drag::begin(&event.surface()?, &event.device()?, &content, gdk::DragAction::MOVE, 0.0, 0.0)?;
    let picture = gtk::Picture::for_paintable(&gtk::WidgetPaintable::new(Some(&tab)).current_image());
    picture.set_size_request(tab.width(), tab.height());
    gtk::DragIcon::for_drag(&drag).set_child(Some(&picture));
    let point = bar.compute_point(&tab, &graphene::Point::new(x as f32, y as f32))?;
    drag.set_hotspot(point.x() as i32, point.y() as i32);
    drag.connect_cancel(|drag, _| drag.drop_done(false));
    drag.connect_dnd_finished(|drag| drag.drop_done(true));
    Some(())
}
