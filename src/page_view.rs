// SPDX-License-Identifier: GPL-3.0-or-later
//! The widget that shows a page's frames and passes input on to it.
use crate::{engine::{self, Frame}, ffi, keyboard, shortcuts, store, window::Window};
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, prelude::*};
use std::{cell::{Cell, RefCell}, collections::VecDeque, time::{Duration, Instant}};

const PRECISE_ONGOING: i32 = 1;
const PRECISE_MOMENTUM: i32 = 2;
const PRECISE_ENDED: i32 = 3;
/// How many device-independent pixels one notch of a wheel scrolls.
const NOTCH: f64 = 120.0;
/// How many milliseconds of a finger's way tell how fast it was as it left the screen.
const FLICK_TIME: u32 = 100;
const PAGE_END_WAIT: Duration = Duration::from_millis(400);
/// Enough for a tab in the overview on a screen with many pixels.
const PREVIEW_WIDTH: f32 = 480.0;
/// For what a page does with a tap, such as to put the cursor into a text field.
const TAP_WAIT: Duration = Duration::from_millis(200);
/// How far a finger may move and still tap or rest.
const TAP_REACH: f64 = 8.0;
/// The radius of the corners of a window.
const CORNER: f64 = 15.0;
/// How far fingers move on a touchpad to go back or forward, and until it is clear that they go sideways.
const SWIPE: f64 = 150.0;
const SWIPE_BEGINS: f64 = 10.0;
/// How long a page gets to show a new size by itself, and then between the times that Globe asks for it.
const RESIZE_WAIT: Duration = Duration::from_millis(100);
const REPAINT_WAIT: Duration = Duration::from_millis(500);
/// For the window to draw without a page that was hidden, before the page's own surface goes away.
const HIDDEN_WAIT: Duration = Duration::from_millis(200);
const BUFFER_WAIT: Duration = Duration::from_millis(30);
const REPAINT_TRIES: u32 = 6;
const FRAME_RATE: f64 = 60.0;
/// The frame rate while a page is late to show its new size.
const LATE_FRAME_RATE: f64 = 1.0;

/// Two fingers on a touchpad that are about to go back or forward, and how much of the way they have done, up to 1.
#[derive(Clone, Copy)]
pub struct Swipe {
    pub back: bool,
    pub way: f64,
}

/// What a finger does that rested on the page for a while, instead of scrolling.
#[derive(Default)]
pub enum Hold {
    #[default]
    No,
    /// The page was asked for its menu, which tells what is under the finger.
    Asked,
    /// The menu of a text field waits for the finger to go, as that may select text instead.
    Field(engine::Event),
    Selects,
    /// There is nothing left to do for the finger.
    Done,
}

/// Keeps the screen on for as long as it exists.
pub struct Awake(u32);
impl Awake {
    fn new(widget: &impl IsA<gtk::Widget>) -> Option<Self> {
        let window = widget.root().and_downcast::<gtk::Window>();
        let cookie = crate::app::application().inhibit(window.as_ref(), gtk::ApplicationInhibitFlags::IDLE, Some("A page plays a video"));
        (cookie != 0).then_some(Self(cookie))
    }
}
impl Drop for Awake {
    fn drop(&mut self) {
        crate::app::application().uninhibit(self.0);
    }
}

thread_local!(
    /// The page that has the mouse for itself, as games do.
    static HOLDER: glib::WeakRef<PageView> = glib::WeakRef::new();
);
fn holder() -> Option<PageView> {
    HOLDER.with(glib::WeakRef::upgrade)
}
extern "C" fn pointer_held() {
    if let Some(page) = holder() {
        unsafe { ffi::gb_view_has_pointer(page.view()) };
        crate::app::toast(&page, "Press Esc to show your mouse");
    }
}
extern "C" fn pointer_moved(dx: f64, dy: f64) {
    let Some(page) = holder().filter(|page| page.view() != 0) else { return };
    let (scale, (x, y)) = (page.scale(), page.imp().pointer.get());
    let state = page.display().default_seat().and_then(|seat| seat.keyboard()).map_or(gdk::ModifierType::empty(), |keyboard| keyboard.modifier_state());
    unsafe { ffi::gb_view_mouse_by(page.view(), x * scale, y * scale, dx * scale, dy * scale, page.imp().buttons.get(), modifiers(state)) };
}
/// The desktop took the mouse back, as it does when the window is left.
extern "C" fn pointer_freed() {
    glib::idle_add_local_once(|| if let Some(page) = holder() {
        page.take_pointer_back();
    });
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PageView {
        pub view: Cell<u64>,
        pub frame: RefCell<Option<Frame>>,
        /// Stands in for the last frame of a page that was out of sight for so long that its memory was taken back.
        pub preview: RefCell<Option<gdk::Texture>>,
        pub viewport: Cell<(i32, i32, f64)>,
        /// Whether the engine paints the page.
        pub seen: Cell<bool>,
        /// The size of a page that decides on it itself, or zero.
        pub fixed_size: Cell<(i32, i32)>,
        /// When the page last got a size or was asked to paint at it, and how often it was asked.
        pub asked_for_size: Cell<Option<(Instant, u32)>>,
        pub pointer: Cell<(f64, f64)>,
        pub buttons: Cell<u32>,
        pub last_click: Cell<Option<(Instant, u32, f64, f64, i32)>>,
        pub glide: RefCell<crate::glide::Glide>,
        pub wheel: RefCell<crate::glide::Wheel>,
        pub glide_clock: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
        pub touched: Cell<Option<Instant>>,
        pub last_frame: Cell<Option<Instant>>,
        pub paint_clock: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
        /// Whether the page itself fills the screen, which Escape always ends.
        pub fills_screen: Cell<bool>,
        pub im: RefCell<Option<gtk::IMMulticontext>>,
        pub im_enabled: Cell<bool>,
        /// When the page was last tapped on.
        pub tapped: Cell<Option<Instant>>,
        pub im_filtering: Cell<bool>,
        pub im_composing: Cell<bool>,
        pub im_committed: RefCell<Option<String>>,
        pub pressed: RefCell<Vec<u32>>,
        pub sent_keys: RefCell<VecDeque<(u64, u32, gdk::ModifierType)>>,
        pub next_input: Cell<u64>,
        pub on_shortcut: RefCell<Option<Box<dyn Fn(u32, gdk::ModifierType)>>>,
        /// How far the fingers on the touchpad have gone, if there are any.
        pub fingers: Cell<Option<(f64, f64)>>,
        /// Whether they may go back or forward.
        pub swipe_offer: Cell<Option<bool>>,
        /// What the fingers on the touchpad do, when it is not scrolling.
        pub swipe: Cell<Option<Swipe>>,
        pub hold: RefCell<Hold>,
        pub finger_is_down: Cell<bool>,
        pub on_menu: RefCell<Option<Box<dyn Fn(engine::Event)>>>,
        pub on_swipe: RefCell<Option<Box<dyn Fn(Option<Swipe>)>>>,
        pub on_frame: RefCell<Option<Box<dyn Fn()>>>,
        /// Hands frames to the compositor of the desktop where that is possible, rather than drawing them into the window.
        pub offload: gtk::GraphicsOffload,
        /// Whether the overview is on the screen, which needs all pages in the window.
        pub in_overview: Cell<bool>,
        /// The shade of the pixel under the page, which is another one each time that the page is drawn.
        pub shade: Cell<bool>,
        /// Keeps the screen on for the page.
        pub awake: RefCell<Option<Awake>>,
        /// Files over the page, which it knows of.
        pub dragged: RefCell<Option<gdk::FileList>>,
        /// Those that were dropped last, until the page made use of them.
        pub dropped: RefCell<Option<(u64, gdk::FileList)>>,
        /// What the page wants the mouse to look like.
        pub cursor: RefCell<Option<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PageView {
        const NAME: &'static str = "GlobePageView";
        type Type = super::PageView;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("page");
            class.set_accessible_role(gtk::AccessibleRole::Document);
        }
    }

    impl ObjectImpl for PageView {
        fn constructed(&self) {
            self.parent_constructed();
            let widget = self.obj();
            widget.set_focusable(true);
            widget.set_hexpand(true);
            widget.set_vexpand(true);
            widget.set_overflow(gtk::Overflow::Hidden);
            self.offload.set_child(Some(&glib::Object::new::<Canvas>()));
            self.offload.set_parent(&*widget);
            widget.add_input();
        }

        fn dispose(&self) {
            self.offload.unparent();
        }
    }

    impl WidgetImpl for PageView {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let fixed = self.fixed_size.get();
            let natural = match orientation {
                gtk::Orientation::Horizontal if fixed.0 > 0 => fixed.0,
                gtk::Orientation::Horizontal => 800,
                _ if fixed.1 > 0 => fixed.1,
                _ => 600,
            };
            (0, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.obj().update_viewport();
            self.offload.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
            // Menus and lists of the page are children, which a widget without a layout manager has to place itself.
            let mut child = self.obj().first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if let Ok(popover) = widget.downcast::<gtk::Popover>() {
                    popover.present();
                }
            }
        }

        /// When nothing but a frame that is handed over has changed, GTK does not draw the window, and GDK keeps the content
        /// that it drew last, along with the frame in it. The engine has two buffers for its frames. It could not get that
        /// one back, and the page would stand still. So one pixel below the page changes with each frame.
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if self.frame.borrow().is_some() {
                let shade = if self.shade.replace(!self.shade.get()) { 0.0 } else { 1.0 };
                snapshot.append_color(&gdk::RGBA::new(shade, shade, shade, 1.0), &graphene::Rect::new(2.0, 2.0, 1.0, 1.0));
            }
            self.parent_snapshot(snapshot);
            let (page, height) = (self.obj(), self.obj().height() as f32);
            page.draw_frame(snapshot, height - page.strip_height(), height);
        }

        fn map(&self) {
            self.parent_map();
            self.obj().update_offload();
            self.obj().update_seen();
        }

        fn unmap(&self) {
            self.obj().set_seen(false);
            self.obj().stop_glide();
            self.parent_unmap();
            glib::timeout_add_local_once(HIDDEN_WAIT, glib::clone!(#[weak(rename_to = page)] self.obj(), move || page.update_offload()));
        }

        fn realize(&self) {
            self.parent_realize();
            let widget = self.obj();
            if let Some(surface) = widget.native().and_then(|native| native.surface()) {
                surface.connect_scale_notify(glib::clone!(#[weak] widget, move |_| {
                    widget.update_viewport();
                    widget.redraw();
                }));
            }
            if let Some(im) = &*self.im.borrow() {
                im.set_client_widget(Some(&*widget));
            }
        }

        fn unrealize(&self) {
            if let Some(im) = &*self.im.borrow() {
                im.set_client_widget(gtk::Widget::NONE);
            }
            self.parent_unrealize();
        }
    }
}

/// Shows the frames of the page that it is in. Nothing else may be drawn here, or the frames could not be handed over.
mod canvas {
    use super::*;

    #[derive(Default)]
    pub struct Canvas;

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "GlobeCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let (width, height) = (widget.width() as f32, widget.height() as f32);
            let Some(page) = widget.ancestor(PageView::static_type()).and_downcast::<PageView>() else { return };
            if page.imp().frame.borrow().is_none() {
                if let Some(preview) = &*page.imp().preview.borrow() {
                    snapshot.append_texture(preview, &graphene::Rect::new(0.0, 0.0, width, height));
                }
                return;
            }
            page.draw_frame(snapshot, 0.0, height - page.strip_height());
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<canvas::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

glib::wrapper! {
    pub struct PageView(ObjectSubclass<imp::PageView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for PageView {
    fn default() -> Self {
        glib::Object::new()
    }
}

fn modifiers(state: gdk::ModifierType) -> u32 {
    let mut result = 0;
    for (flag, bit) in [
        (gdk::ModifierType::ALT_MASK, 1),
        (gdk::ModifierType::CONTROL_MASK, 2),
        (gdk::ModifierType::SHIFT_MASK, 4),
        (gdk::ModifierType::SUPER_MASK, 8),
    ] {
        if state.contains(flag) {
            result |= bit;
        }
    }
    result
}

fn button_bit(button: u32) -> u32 {
    match button {
        1 => 1,
        3 => 2,
        2 => 4,
        8 => 8,
        9 => 16,
        _ => 0,
    }
}

impl PageView {
    /// The surface that the page is on, and where it is there.
    fn place(&self) -> Option<(gtk::Native, f64, f64)> {
        let native = self.native()?;
        let origin = self.compute_point(&native, &graphene::Point::zero())?;
        let (left, top) = native.surface_transform();
        Some((native, origin.x() as f64 + left, origin.y() as f64 + top))
    }

    /// Draws what the last frame has between these two heights.
    fn draw_frame(&self, snapshot: &gtk::Snapshot, top: f32, bottom: f32) {
        let Some(frame) = self.imp().frame.borrow().clone() else { return };
        // A frame keeps its size until the page has painted one of the new size, rather than being stretched.
        let scale = self.scale();
        let size = |length: i32| (length as f64 / scale) as f32;
        let (width, bottom) = (size(frame.width as i32).min(self.width() as f32), size(frame.height as i32).min(bottom));
        if bottom <= top {
            return;
        }
        snapshot.save();
        // With a fractional scale the page can begin between two pixels of the screen, which would blur it.
        if let Some((_, x, y)) = self.place() {
            let shift = |at: f64| (((at * scale).round() - at * scale) / scale) as f32;
            snapshot.translate(&graphene::Point::new(shift(x), shift(y)));
        }
        snapshot.push_clip(&graphene::Rect::new(0.0, top, width, bottom - top));
        snapshot.append_texture(&frame.texture, &graphene::Rect::new(0.0, 0.0, size(frame.texture.width()), size(frame.texture.height())));
        snapshot.pop();
        snapshot.restore();
    }

    /// How much of the page is beside the round corners at the bottom of the window. The desktop can't cut what is handed
    /// over to it, and GTK would have to draw the whole page for each frame. So it only draws this part.
    fn strip_height(&self) -> f32 {
        let Some((native, _, y)) = self.place() else { return 0.0 };
        let Some(window) = native.downcast_ref::<gtk::Window>().filter(|window| !window.is_maximized() && !window.is_fullscreen()) else { return 0.0 };
        let end = y + self.height() as f64;
        let least = (CORNER - (window.height() as f64 + native.surface_transform().1 - end)).ceil() as i32;
        if least <= 0 {
            return 0.0;
        }
        // The two parts have to meet between two pixels of the screen, or there would be a line. The page begins at one.
        let whole = |at: f64| (at - at.round()).abs() < 0.001;
        let scale = self.scale();
        (least..self.height()).find(|strip| whole((self.height() - strip) as f64 * scale)).unwrap_or(self.height()) as f32
    }

    pub fn view(&self) -> u64 {
        self.imp().view.get()
    }

    /// The scale of the monitor, which can be a fraction.
    pub fn scale(&self) -> f64 {
        let surface = self.native().and_then(|native| native.surface());
        // A popover has no surface before it is shown, but will be where its window is.
        surface.or_else(|| self.root().and_then(|root| root.surface())).map_or(1.0, |surface| surface.scale())
    }

    pub fn attach(&self, view: u64) {
        let imp = self.imp();
        imp.view.set(view);
        imp.viewport.set((0, 0, 0.0));
        engine::show_frames(view, glib::clone!(#[weak(rename_to = widget)] self, move |frame| {
            widget.imp().frame.replace(Some(frame));
            widget.imp().last_frame.set(Some(Instant::now()));
            widget.imp().preview.take();
            widget.update_offload();
            widget.check_size();
            widget.redraw();
            if let Some(callback) = &*widget.imp().on_frame.borrow() {
                callback();
            }
        }));
        self.update_viewport();
        // A new view is taken for visible.
        unsafe { ffi::gb_view_set_visible(view, false) };
        self.update_seen();
        unsafe { ffi::gb_view_set_focus(view, self.has_focus()) };
    }

    pub fn detach(&self) {
        self.stop_glide();
        self.imp().hold.take();
        self.set_awake(false);
        self.let_pointer_go();
        self.imp().dragged.take();
        self.set_seen(false);
        let view = self.imp().view.replace(0);
        self.imp().frame.replace(None);
        self.imp().asked_for_size.set(None);
        if view != 0 {
            engine::destroy_view(view);
        }
        self.redraw();
    }

    pub fn is_seen(&self) -> bool {
        self.imp().seen.get()
    }

    /// Has the engine paint the page while it is on the screen. The overview has the pages of all tabs there, but shows the
    /// others as they were last. To wake them all would only keep it from opening at once.
    pub fn update_seen(&self) {
        let behind = || self.frame().is_some() && self.ancestor(adw::TabView::static_type()).and_downcast::<adw::TabView>()
            .is_some_and(|tabs| tabs.selected_page().is_none_or(|page| !self.is_ancestor(&page.child())));
        self.set_seen(self.view() != 0 && self.is_mapped() && !behind());
    }

    fn set_seen(&self, seen: bool) {
        if self.imp().seen.replace(seen) == seen {
            return;
        }
        unsafe { ffi::gb_view_set_visible(self.view(), seen) };
        if seen {
            self.follow_window();
        } else if let Some((clock, handler)) = self.imp().paint_clock.take() {
            clock.disconnect(handler);
        }
    }

    /// GTK has nothing to make a small picture for the overview from while the compositor of the desktop shows the page.
    pub fn set_in_overview(&self, on: bool) {
        self.imp().in_overview.set(on);
        self.update_offload();
    }

    /// Only a page on the screen may have a surface of its own, and only for frames in GPU memory. With each frame of the
    /// window, GTK asks the desktop to tell when to draw every such surface again. The desktop never answers for one that
    /// shows nothing, but does so for all at once when the surface goes away. After some minutes of video beside a few
    /// other tabs, that was more than fits into the connection, and the desktop closed it.
    fn update_offload(&self) {
        let imp = self.imp();
        let on = self.is_mapped() && !imp.in_overview.get() && imp.frame.borrow().as_ref().is_some_and(|frame| frame.texture.is::<gdk::DmabufTexture>());
        imp.offload.set_enabled(if on { gtk::GraphicsOffloadEnabled::Enabled } else { gtk::GraphicsOffloadEnabled::Disabled });
    }

    fn window_id(&self) -> u64 {
        self.root().and_downcast::<gtk::ApplicationWindow>().map_or(0, |window| window.id() as u64)
    }

    /// Has the page paint just after the window has drawn. The engine has two buffers, and gets one back only after
    /// the window drew the other. If the page wants to paint just before that, it misses the frame, and so half of all
    /// frames while it scrolls. If it paints much later, the window has drawn already.
    fn follow_window(&self) {
        let imp = self.imp();
        unsafe { ffi::gb_view_set_frame_rate(self.view(), self.window_id(), FRAME_RATE) };
        if imp.paint_clock.borrow().is_some() {
            return;
        }
        let Some(clock) = self.frame_clock() else { return };
        let window = self.window_id();
        let handler = clock.connect_after_paint(move |clock| {
            let (interval, _) = clock.refresh_info(clock.frame_time());
            unsafe { ffi::gb_set_paint_time(window, glib::monotonic_time() + interval / 5, interval) };
        });
        imp.paint_clock.replace(Some((clock, handler)));
    }

    fn redraw(&self) {
        if let Some(canvas) = self.imp().offload.child() {
            canvas.queue_draw();
        }
    }

    pub fn fills_screen(&self) -> bool {
        self.imp().fills_screen.get()
    }
    pub fn set_fills_screen(&self, fills: bool) {
        self.imp().fills_screen.set(fills);
    }

    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().frame.borrow().as_ref().map(|frame| frame.texture.clone())
    }

    /// The last frame, which stays when the page is not on the screen, and how much of it is painted.
    pub fn frame(&self) -> Option<(gdk::Texture, i32, i32)> {
        let frame = self.imp().frame.borrow().as_ref().map(|frame| (frame.texture.clone(), frame.width as i32, frame.height as i32));
        frame.or_else(|| self.imp().preview.borrow().as_ref().map(|preview| (preview.clone(), preview.width(), preview.height())))
    }

    /// The top of the page as a picture of this size at most.
    pub fn picture(&self, width: f32, height: f32) -> Option<gdk::Texture> {
        let (texture, shown_width, shown_height) = self.frame().filter(|(_, width, height)| *width > 0 && *height > 0)?;
        let scale = width / shown_width as f32;
        let snapshot = gtk::Snapshot::new();
        snapshot.append_scaled_texture(&texture, gsk::ScalingFilter::Trilinear, &graphene::Rect::new(0.0, 0.0, texture.width() as f32 * scale, texture.height() as f32 * scale));
        let painted = graphene::Rect::new(0.0, 0.0, width, (shown_height as f32 * scale).min(height).round());
        Some(self.native()?.renderer()?.render_texture(snapshot.to_node()?, Some(&painted)))
    }

    /// Replaces the last frame by a small picture of it, which is enough for the overview and until the page paints again.
    pub fn shrink_frame(&self) {
        let imp = self.imp();
        let Some(frame) = imp.frame.take() else { return };
        self.redraw();
        let Some(renderer) = self.native().and_then(|native| native.renderer()) else { return };
        let shrink = (PREVIEW_WIDTH / frame.width as f32).min(1.0);
        let size = |length: i32| length as f32 * shrink;
        let snapshot = gtk::Snapshot::new();
        let bounds = graphene::Rect::new(0.0, 0.0, size(frame.texture.width()), size(frame.texture.height()));
        snapshot.append_scaled_texture(&frame.texture, gsk::ScalingFilter::Trilinear, &bounds);
        let painted = graphene::Rect::new(0.0, 0.0, size(frame.width).round(), size(frame.height).round());
        imp.preview.replace(snapshot.to_node().map(|node| renderer.render_texture(node, Some(&painted))));
    }

    /// Calls back for a key that the page made no use of.
    pub fn connect_shortcut(&self, callback: impl Fn(u32, gdk::ModifierType) + 'static) {
        self.imp().on_shortcut.replace(Some(Box::new(callback)));
    }

    pub fn connect_swipe(&self, callback: impl Fn(Option<Swipe>) + 'static) {
        self.imp().on_swipe.replace(Some(Box::new(callback)));
    }

    /// For the menus that the page view held back.
    pub fn connect_menu(&self, callback: impl Fn(engine::Event) + 'static) {
        self.imp().on_menu.replace(Some(Box::new(callback)));
    }

    pub fn connect_frame(&self, callback: impl Fn() + 'static) {
        self.imp().on_frame.replace(Some(Box::new(callback)));
    }

    pub fn key_was_unhandled(&self, input: u64) {
        let key = {
            let mut sent = self.imp().sent_keys.borrow_mut();
            sent.iter().position(|key| key.0 == input).and_then(|index| sent.remove(index))
        };
        if let (Some((_, key, state)), Some(callback)) = (key, &*self.imp().on_shortcut.borrow()) {
            callback(key, state);
        }
    }

    pub fn set_input_method(&self, enabled: bool, x: i64, y: i64, height: i64) {
        let imp = self.imp();
        let scale = self.scale();
        if let Some(im) = &*imp.im.borrow() {
            if imp.im_enabled.replace(enabled) != enabled {
                if enabled && self.has_focus() {
                    im.focus_in();
                    // Not when a page does this by itself.
                    if imp.tapped.take().is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
                        keyboard::show(im);
                    }
                } else {
                    im.focus_out();
                    im.reset();
                }
            }
            let place = |value: i64| (value as f64 / scale) as i32;
            im.set_cursor_location(&gdk::Rectangle::new(place(x), place(y), 1, place(height).max(1)));
        }
    }

    pub fn update_viewport(&self) {
        let imp = self.imp();
        let view = imp.view.get();
        // A page that is out of sight still has the size that it had when it was last seen.
        let shown = self.is_mapped() && self.width() > 0 && self.height() > 0;
        let (width, height) = if shown { (self.width(), self.height()) } else { self.expected_size() };
        if view == 0 || width <= 0 || height <= 0 {
            return;
        }
        let scale = self.scale();
        let size = |length: i32| (length as f64 * scale).round() as i32;
        let viewport = (size(width), size(height), scale);
        if imp.viewport.replace(viewport) != viewport {
            unsafe { ffi::gb_view_set_viewport(view, viewport.0, viewport.1, scale) };
            if shown {
                self.await_size();
                if let Some(window) = Window::of(self) {
                    window.resize_hidden_pages_soon();
                }
            }
        }
    }

    /// The size that a page will have when its tab is shown. GTK gives it none until then, and without one the engine would
    /// lay the page out with a width of zero, which takes much more memory and misleads its scripts. A wrong size has it lay
    /// the page out again as the tab is shown, into larger buffers.
    fn expected_size(&self) -> (i32, i32) {
        if self.imp().fixed_size.get().0 > 0 {
            return self.imp().fixed_size.get();
        }
        if let Some(tabs) = self.ancestor(adw::TabView::static_type())
            && tabs.width() > 0
        {
            return (tabs.width(), tabs.height());
        }
        // The window is not on the screen yet either. It opens as the last one was, which may have filled the screen.
        let Some(window) = self.root().and_downcast::<gtk::Window>() else { return (0, 0) };
        let (width, height) = window.default_size();
        if window.is_maximized() != store::flag("window-maximized", false) {
            return (width, height);
        }
        (store::number("page-width", width as i64) as i32, store::number("page-height", height as i64) as i32)
    }

    pub fn set_fixed_size(&self, width: i32, height: i32) {
        if self.imp().fixed_size.replace((width, height)) != (width, height) {
            self.queue_resize();
            if !self.is_mapped() {
                self.update_viewport();
            }
        }
    }
    pub fn has_frame_of_its_size(&self) -> bool {
        let (width, height, _) = self.imp().viewport.get();
        self.imp().frame.borrow().as_ref().is_some_and(|frame| (frame.width, frame.height) == (width, height))
    }

    fn await_size(&self) {
        self.stop_awaiting_size();
        self.imp().asked_for_size.set(Some((Instant::now(), 0)));
    }

    fn stop_awaiting_size(&self) {
        if let Some((_, tries)) = self.imp().asked_for_size.take()
            && tries > 0
        {
            unsafe { ffi::gb_view_set_frame_rate(self.view(), self.window_id(), FRAME_RATE) };
        }
    }

    /// Sees to it that the page shows its new size. While a video plays, the engine can drop the page's frame of the new
    /// size for one of the video's at the old size, and stay at that until the page changes by itself.
    fn check_size(&self) {
        let imp = self.imp();
        let Some((asked, tries)) = imp.asked_for_size.get() else { return };
        let (width, height, _) = imp.viewport.get();
        if imp.frame.borrow().as_ref().is_some_and(|frame| (frame.width, frame.height) == (width, height)) || tries == REPAINT_TRIES {
            self.stop_awaiting_size();
        } else if asked.elapsed() > if tries == 0 { RESIZE_WAIT } else { REPAINT_WAIT } {
            imp.asked_for_size.set(Some((Instant::now(), tries + 1)));
            // Fewer frames of a video leave the page's own frame the time to get ready.
            if tries == 0 {
                unsafe { ffi::gb_view_set_frame_rate(self.view(), self.window_id(), LATE_FRAME_RATE) };
            }
            // The engine has two buffers, and GTK holds both until it has drawn the frame that just came. A page that
            // paints before that has to wait for the next frame, which is far away now.
            glib::timeout_add_local_once(BUFFER_WAIT, glib::clone!(#[weak(rename_to = widget)] self, move || widget.repaint_late_page()));
        }
    }

    fn repaint_late_page(&self) {
        let (view, (width, height, scale)) = (self.view(), self.imp().viewport.get());
        if view != 0 && self.imp().asked_for_size.get().is_some_and(|(_, tries)| tries > 0) {
            // Another scale has the page paint everything without a resize that its scripts would hear of.
            unsafe {
                ffi::gb_view_set_viewport(view, width, height, scale * (1.0 + 1e-9));
                ffi::gb_view_set_viewport(view, width, height, scale);
            }
        }
    }

    fn send_mouse(&self, kind: i32, button: u32, state: gdk::ModifierType, clicks: i32) {
        let imp = self.imp();
        let view = imp.view.get();
        if view == 0 {
            return;
        }
        let scale = self.scale();
        let (x, y) = imp.pointer.get();
        unsafe { ffi::gb_view_mouse(view, kind, x * scale, y * scale, button, imp.buttons.get(), modifiers(state), clicks) };
    }

    /// A menu that opens on a press gets the release, as does a drag and drop. The page has to hear of it before anything
    /// else, or it takes the button for held from then on. The state is that of an event from the mouse.
    fn release_lost_buttons(&self, state: gdk::ModifierType) {
        let imp = self.imp();
        // A finger that selects text holds a button that the desktop does not know of.
        if matches!(*imp.hold.borrow(), Hold::Selects) {
            return;
        }
        for (bit, mask) in [(1, gdk::ModifierType::BUTTON1_MASK), (2, gdk::ModifierType::BUTTON3_MASK), (4, gdk::ModifierType::BUTTON2_MASK)] {
            if imp.buttons.get() & bit != 0 && !state.contains(mask) {
                imp.buttons.set(imp.buttons.get() & !bit);
                self.send_mouse(1, bit, state, 1);
            }
        }
    }

    fn send_scroll(&self, dx: f64, dy: f64, precise: bool, phase: i32, state: gdk::ModifierType) {
        let view = self.view();
        if view == 0 {
            return;
        }
        let scale = self.scale();
        let (x, y) = self.imp().pointer.get();
        // The place is in pixels of the screen, but the distance is in those of the page.
        unsafe { ffi::gb_view_scroll(view, x * scale, y * scale, dx, dy, precise, phase, modifiers(state)) };
    }

    /// Nothing in the page scrolls the way that the fingers on the touchpad went at first.
    pub fn offer_swipe(&self, back: bool) {
        if self.imp().fingers.get().is_some() {
            self.imp().swipe_offer.set(Some(back));
            self.swipe_by(0.0, 0.0);
        }
    }

    /// The fingers on the touchpad went on. Returns whether that was a swipe, of which the page does not hear.
    fn swipe_by(&self, dx: f64, dy: f64) -> bool {
        let imp = self.imp();
        let Some((x, y)) = imp.fingers.get().map(|(x, y)| (x + dx, y + dy)) else { return false };
        imp.fingers.set(Some((x, y)));
        if let Some(swipe) = imp.swipe.get() {
            if y.abs() <= x.abs().max(SWIPE_BEGINS) {
                let further = if swipe.back { -dx } else { dx } / SWIPE;
                self.set_swipe(Some(Swipe { way: (swipe.way + further).clamp(0.0, 1.0), ..swipe }));
                return true;
            }
            // They scroll after all.
            self.set_swipe(None);
            return false;
        }
        // They seldom go straight, and a page that scrolls down often moves a little sideways first.
        let Some(back) = imp.swipe_offer.get().filter(|_| x.hypot(y) >= SWIPE_BEGINS) else { return false };
        imp.swipe_offer.set(None);
        if x.abs() < 2.0 * y.abs() || (x < 0.0) != back {
            return false;
        }
        self.stop_glide();
        self.send_scroll(0.0, 0.0, true, PRECISE_ENDED, gdk::ModifierType::empty());
        self.set_swipe(Some(Swipe { back, way: (x.abs() / SWIPE).min(1.0) }));
        true
    }

    fn set_swipe(&self, swipe: Option<Swipe>) {
        let imp = self.imp();
        if (imp.swipe.replace(swipe).is_some() || swipe.is_some()) && let Some(callback) = &*imp.on_swipe.borrow() {
            callback(swipe);
        }
    }

    /// A finger rests on the page. Only the page knows what is there, and tells when it is asked for its menu.
    fn ask_what_is_held(&self) {
        self.grab_focus();
        self.imp().hold.replace(Hold::Asked);
        for (kind, buttons) in [(2, 0), (0, 2), (1, 0)] {
            self.imp().buttons.set(buttons);
            self.send_mouse(kind, if kind == 2 { 0 } else { 2 }, gdk::ModifierType::empty(), 1);
        }
    }

    /// Takes the menu that the page wants to show, and returns it if it is to be shown now.
    pub fn menu_to_show(&self, event: engine::Event) -> Option<engine::Event> {
        let imp = self.imp();
        if !matches!(*imp.hold.borrow(), Hold::Asked) {
            return Some(event);
        }
        // From now on the finger does not scroll.
        self.send_scroll(0.0, 0.0, true, PRECISE_MOMENTUM, gdk::ModifierType::empty());
        self.send_scroll(0.0, 0.0, true, PRECISE_ENDED, gdk::ModifierType::empty());
        let is_down = imp.finger_is_down.get();
        let is_on_selection = event.s3.as_deref().is_some_and(|text| !text.trim().is_empty());
        if is_on_selection || event.c & (engine::MENU_LINK | engine::MENU_IMAGE | engine::MENU_MEDIA) != 0 {
            imp.hold.replace(Hold::Done);
            return Some(event);
        }
        if event.c & engine::MENU_EDITABLE != 0 {
            imp.hold.replace(if is_down { Hold::Field(event) } else { return Some(event) });
            return None;
        }
        self.select_held_word();
        if !is_down {
            self.end_hold(true);
        }
        None
    }

    /// Selects the word under the finger, and more once it moves.
    fn select_held_word(&self) {
        self.imp().hold.replace(Hold::Selects);
        self.imp().buttons.set(1);
        self.send_mouse(0, 1, gdk::ModifierType::empty(), 2);
    }

    /// The finger that rested on the page is gone, or another one came. Returns whether it did more than scrolling.
    fn end_hold(&self, lifted: bool) -> bool {
        let imp = self.imp();
        match imp.hold.take() {
            Hold::No => return false,
            Hold::Asked => {
                imp.hold.replace(Hold::Asked);
            }
            Hold::Field(event) => if lifted && let Some(callback) = &*imp.on_menu.borrow() {
                callback(event);
            },
            Hold::Selects => {
                imp.buttons.set(0);
                // Outside of the page, as this would be a click for what is under the finger.
                let place = imp.pointer.replace((-10.0, -10.0));
                self.send_mouse(1, 1, gdk::ModifierType::empty(), 2);
                imp.pointer.set(place);
            }
            Hold::Done => {}
        }
        true
    }

    /// Fingers came down, on a touchpad or a touchscreen, and hold the page. Returns whether it was moving.
    fn hold_page(&self) -> bool {
        let imp = self.imp();
        let moved = imp.glide.borrow().moves();
        imp.glide.borrow_mut().touch();
        imp.touched.set(Some(Instant::now()));
        self.end_glide();
        moved
    }

    /// Fingers let the page go with a speed, in pixels per second.
    fn let_page_go(&self, x: f64, y: f64) {
        let imp = self.imp();
        self.end_glide();
        let touched_for = imp.touched.take().map_or(f64::MAX, |at| at.elapsed().as_secs_f64());
        if !imp.glide.borrow_mut().push(x, y, touched_for) {
            return self.send_scroll(0.0, 0.0, true, PRECISE_ENDED, gdk::ModifierType::empty());
        }
        // The engine would let the page glide by itself, but not after it got some momentum from here.
        self.send_scroll(0.0, 0.0, true, PRECISE_MOMENTUM, gdk::ModifierType::empty());
        let Some(clock) = self.frame_clock() else { return };
        let last = Cell::new(clock.frame_time());
        let start = Instant::now();
        // After the window drew, the engine has the most time to paint the next step.
        let step = clock.connect_after_paint(glib::clone!(#[weak(rename_to = widget)] self, move |clock| {
            let now = clock.frame_time();
            let (x, y) = widget.imp().glide.borrow_mut().step((now - last.replace(now)).max(0) as f64 / 1e6);
            widget.send_scroll(x, y, true, PRECISE_MOMENTUM, gdk::ModifierType::empty());
            // A page that shows nothing new for so long has come to its end.
            let stands = start.elapsed() > PAGE_END_WAIT && widget.imp().last_frame.get().is_none_or(|frame| frame.elapsed() > PAGE_END_WAIT);
            if stands || !widget.imp().glide.borrow().moves() {
                widget.stop_glide();
            }
        }));
        clock.begin_updating();
        imp.glide_clock.replace(Some((clock, step)));
    }

    fn end_glide(&self) {
        if let Some((clock, step)) = self.imp().glide_clock.take() {
            clock.disconnect(step);
            clock.end_updating();
            self.send_scroll(0.0, 0.0, true, PRECISE_ENDED, gdk::ModifierType::empty());
        }
    }

    fn stop_glide(&self) {
        self.imp().glide.borrow_mut().stop();
        self.end_glide();
    }

    fn count_clicks(&self, button: u32) -> i32 {
        let settings = self.settings();
        let limit = Duration::from_millis(settings.gtk_double_click_time().max(0) as u64);
        let reach = settings.gtk_double_click_distance() as f64;
        let (x, y) = self.imp().pointer.get();
        let clicks = match self.imp().last_click.get() {
            Some((at, last, px, py, count)) if last == button && at.elapsed() < limit && (x - px).abs() <= reach && (y - py).abs() <= reach => count % 3 + 1,
            _ => 1,
        };
        self.imp().last_click.set(Some((Instant::now(), button, x, y, clicks)));
        clicks
    }

    fn send_key(&self, down: bool, key: gdk::Key, code: u32, state: gdk::ModifierType) {
        use glib::translate::IntoGlib;
        let imp = self.imp();
        let keyval = key.into_glib();
        let repeat = {
            let mut pressed = imp.pressed.borrow_mut();
            let held = pressed.contains(&code);
            if down && !held {
                pressed.push(code);
            } else if !down {
                pressed.retain(|other| *other != code);
            }
            down && held
        };
        let unmodified = self.display().translate_key(code, gdk::ModifierType::empty(), 0).map_or(0, |key| key.0.into_glib());
        let input = imp.next_input.get() + 1;
        imp.next_input.set(input);
        if down {
            let mut sent = imp.sent_keys.borrow_mut();
            sent.push_back((input, keyval, state));
            if sent.len() > 64 {
                sent.pop_front();
            }
        }
        unsafe { ffi::gb_view_key(imp.view.get(), input, down, keyval, code, unmodified, modifiers(state), repeat) };
    }

    /// Lets the input method see a key first. Returns whether it kept the key to itself.
    fn filter_key(&self, controller: &gtk::EventControllerKey, key: gdk::Key) -> bool {
        let imp = self.imp();
        if !imp.im_enabled.get() {
            return false;
        }
        let (Some(event), Some(im)) = (controller.current_event(), imp.im.borrow().clone()) else { return false };
        imp.im_committed.replace(None);
        imp.im_filtering.set(true);
        let kept = im.filter_keypress(&event);
        imp.im_filtering.set(false);
        match imp.im_committed.take() {
            // The text of the key itself goes to the page as a key, so that it hears of the key press.
            Some(text) if key.to_unicode().is_some_and(|c| text == c.to_string()) => false,
            Some(text) => {
                unsafe { ffi::gb_view_ime_commit(imp.view.get(), engine::c(&text).as_ptr()) };
                true
            }
            None => kept,
        }
    }

    pub fn set_page_cursor(&self, name: Option<String>) {
        if !self.holds_pointer() {
            self.set_cursor_from_name(name.as_deref());
        }
        self.imp().cursor.replace(name);
    }

    fn holds_pointer(&self) -> bool {
        holder().as_ref() == Some(self)
    }
    /// The page wants the mouse for itself.
    pub fn hold_pointer(&self) {
        let imp = self.imp();
        let (x, y) = imp.pointer.get();
        let surface = self.native().and_then(|native| native.surface()).filter(|_| self.has_focus() && self.contains(x, y));
        let device = self.display().default_seat().and_then(|seat| seat.pointer());
        let held = surface.zip(device).is_some_and(|(surface, device)| unsafe {
            ffi::gb_pointer_hold(surface.as_ptr() as *mut _, device.as_ptr() as *mut _, pointer_held, pointer_moved, pointer_freed)
        });
        if !held {
            return unsafe { ffi::gb_view_exit_pointer_lock(self.view()) };
        }
        HOLDER.with(|holder| holder.set(Some(self)));
        self.set_tooltip_text(None);
        self.set_cursor_from_name(Some("none"));
    }
    pub fn let_pointer_go(&self) {
        if self.holds_pointer() {
            HOLDER.with(|holder| holder.set(None));
            unsafe { ffi::gb_pointer_let_go() };
            self.set_cursor_from_name(self.imp().cursor.borrow().as_deref());
        }
    }
    /// Without the page having asked for it.
    fn take_pointer_back(&self) {
        if self.holds_pointer() {
            self.let_pointer_go();
            unsafe { ffi::gb_view_exit_pointer_lock(self.view()) };
        }
    }

    /// The page does not get the end of a press, as something else has it now.
    pub fn cancel_press(&self) {
        self.imp().buttons.set(0);
        self.send_mouse(4, 0, gdk::ModifierType::empty(), 0);
    }

    pub fn set_awake(&self, on: bool) {
        let imp = self.imp();
        if !on {
            imp.awake.take();
        } else if imp.awake.borrow().is_none() {
            imp.awake.replace(Awake::new(self));
        }
    }

    /// Returns the files that were dropped, if the page made no use of this drop.
    pub fn take_dropped(&self, id: u64) -> Option<gdk::FileList> {
        self.imp().dropped.borrow_mut().take_if(|(drop, _)| *drop == id).map(|(_, files)| files)
    }

    fn send_drag(&self, kind: i32, files: Option<&gdk::FileList>) -> u64 {
        let paths: Vec<String> = files.map(|files| files.files()).into_iter().flatten().filter_map(|file| file.path())
            .map(|path| path.to_string_lossy().into_owned()).filter(|path| !path.contains('\n')).collect();
        let (scale, (x, y)) = (self.scale(), self.imp().pointer.get());
        let state = self.display().default_seat().and_then(|seat| seat.keyboard()).map_or(gdk::ModifierType::empty(), |keyboard| keyboard.modifier_state());
        unsafe { ffi::gb_view_drag(self.view(), kind, x * scale, y * scale, modifiers(state), engine::c(&paths.join("\n")).as_ptr()) }
    }

    /// Files from other programs.
    fn add_drop(&self) {
        // The page is told which files there are as soon as they are over it.
        let drop = gtk::DropTarget::builder().actions(gdk::DragAction::COPY).preload(true).build();
        drop.set_types(&[gdk::FileList::static_type()]);
        // Without a page they are for the window.
        drop.connect_accept(glib::clone!(#[weak(rename_to = widget)] self, #[upgrade_or] false, move |_, drop| widget.view() != 0 && drop.formats().contains_type(gdk::FileList::static_type())));
        let begin = glib::clone!(#[weak(rename_to = widget)] self, #[upgrade_or] false, move |files: Option<gdk::FileList>| {
            let imp = widget.imp();
            if widget.view() == 0 || imp.dragged.borrow().is_some() {
                return widget.view() != 0;
            }
            let Some(files) = files else { return false };
            widget.send_drag(0, Some(&files));
            imp.dragged.replace(Some(files));
            true
        });
        let files_of = |drop: &gtk::DropTarget| drop.value().and_then(|value| value.get::<gdk::FileList>().ok());
        drop.connect_value_notify(glib::clone!(#[strong] begin, move |drop| if let Some(files) = files_of(drop) {
            begin(Some(files));
        }));
        let moves = glib::clone!(#[weak(rename_to = widget)] self, #[upgrade_or] gdk::DragAction::empty(), move |x: f64, y: f64| {
            if widget.view() == 0 {
                return gdk::DragAction::empty();
            }
            if widget.imp().pointer.replace((x, y)) != (x, y) && widget.imp().dragged.borrow().is_some() {
                widget.send_drag(1, None);
            }
            gdk::DragAction::COPY
        });
        drop.connect_enter(glib::clone!(#[strong] moves, move |_, x, y| moves(x, y)));
        drop.connect_motion(move |_, x, y| moves(x, y));
        drop.connect_leave(glib::clone!(#[weak(rename_to = widget)] self, move |_| {
            // It also leaves once it was dropped, which has taken the files.
            if widget.imp().dragged.take().is_some() && widget.view() != 0 {
                widget.send_drag(2, None);
            }
        }));
        drop.connect_drop(glib::clone!(#[weak(rename_to = widget)] self, #[upgrade_or] false, move |_, value, x, y| {
            widget.imp().pointer.set((x, y));
            if !begin(value.get::<gdk::FileList>().ok()) {
                return false;
            }
            let Some(files) = widget.imp().dragged.take() else { return false };
            let id = widget.send_drag(3, None);
            widget.imp().dropped.replace(Some((id, files)));
            widget.grab_focus();
            true
        }));
        self.add_controller(drop);
    }

    fn add_input(&self) {
        self.add_drop();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(#[weak(rename_to = widget)] self, move |controller, x, y| {
            let moved = widget.imp().pointer.replace((x, y)) != (x, y);
            widget.release_lost_buttons(controller.current_event_state());
            if moved {
                widget.send_mouse(2, 0, controller.current_event_state(), 0);
            }
        }));
        motion.connect_enter(glib::clone!(#[weak(rename_to = widget)] self, move |controller, x, y| {
            widget.imp().pointer.set((x, y));
            widget.send_mouse(2, 0, controller.current_event_state(), 0);
        }));
        motion.connect_leave(glib::clone!(#[weak(rename_to = widget)] self, move |controller| {
            widget.send_mouse(3, 0, controller.current_event_state(), 0);
        }));
        self.add_controller(motion);

        // A click gesture gives up on a press that turns into a drag, but a page must hear of every release.
        let buttons = gtk::EventControllerLegacy::new();
        buttons.connect_event(glib::clone!(#[weak(rename_to = widget)] self, #[upgrade_or] glib::Propagation::Proceed, move |_, event| {
            let Some(event) = event.downcast_ref::<gdk::ButtonEvent>() else { return glib::Propagation::Proceed };
            let (button, bit) = (event.button(), button_bit(event.button()));
            let imp = widget.imp();
            if imp.view.get() == 0 || bit == 0 {
                return glib::Propagation::Proceed;
            }
            if let (Some((x, y)), Some(native)) = (event.position(), widget.native()) {
                let (left, top) = native.surface_transform();
                let point = graphene::Point::new((x - left) as f32, (y - top) as f32);
                if let Some(point) = native.compute_point(&widget, &point) {
                    imp.pointer.set((point.x() as f64, point.y() as f64));
                }
            }
            if event.event_type() == gdk::EventType::ButtonPress {
                imp.hold.take();
                widget.stop_glide();
                widget.grab_focus();
                // The state is that from before this press.
                widget.release_lost_buttons(event.modifier_state());
                imp.buttons.set(imp.buttons.get() | bit);
                let clicks = widget.count_clicks(button);
                widget.send_mouse(0, bit, event.modifier_state(), clicks);
            } else {
                imp.buttons.set(imp.buttons.get() & !bit);
                let clicks = imp.last_click.get().map_or(1, |click| click.4);
                widget.send_mouse(1, bit, event.modifier_state(), clicks);
            }
            glib::Propagation::Stop
        }));
        self.add_controller(buttons);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES | gtk::EventControllerScrollFlags::KINETIC);
        scroll.connect_scroll(glib::clone!(#[weak(rename_to = widget)] self, #[upgrade_or] glib::Propagation::Proceed, move |controller, dx, dy| {
            let state = controller.current_event_state();
            if controller.unit() == gdk::ScrollUnit::Surface {
                if !widget.swipe_by(dx, dy) {
                    widget.send_scroll(dx, dy, true, PRECISE_ONGOING, state);
                }
                return glib::Propagation::Stop;
            }
            widget.stop_glide();
            // With Ctrl it zooms.
            let notch = if state.contains(gdk::ModifierType::CONTROL_MASK) || !store::flag("wheel-speedup", true) {
                NOTCH
            } else {
                NOTCH * widget.imp().wheel.borrow_mut().turn(if dy != 0.0 { dy } else { dx }, controller.current_event_time() as f64 / 1000.0)
            };
            if state.contains(gdk::ModifierType::SHIFT_MASK) && dx == 0.0 {
                widget.send_scroll(dy * notch, 0.0, false, 0, state);
            } else {
                widget.send_scroll(dx * notch, dy * notch, false, 0, state);
            }
            glib::Propagation::Stop
        }));
        scroll.connect_scroll_begin(glib::clone!(#[weak(rename_to = widget)] self, move |_| {
            widget.imp().fingers.set(Some((0.0, 0.0)));
            widget.imp().swipe_offer.set(None);
            widget.set_swipe(None);
            widget.hold_page();
        }));
        scroll.connect_decelerate(glib::clone!(#[weak(rename_to = widget)] self, move |_, x, y| {
            widget.imp().fingers.set(None);
            let Some(swipe) = widget.imp().swipe.get() else { return widget.let_page_go(x, y) };
            widget.set_swipe(None);
            if swipe.way == 1.0 {
                unsafe { ffi::gb_view_go(widget.view(), if swipe.back { -1 } else { 1 }) };
            }
        }));
        self.add_controller(scroll);

        let pinch = gtk::GestureZoom::new();
        let last = std::rc::Rc::new(Cell::new(1.0));
        let pinched = std::rc::Rc::new(Cell::new(false));
        pinch.connect_begin(glib::clone!(#[strong] last, #[strong] pinched, move |_, _| {
            last.set(1.0);
            pinched.set(true);
        }));
        pinch.connect_scale_changed(glib::clone!(#[weak(rename_to = widget)] self, move |gesture, scale| {
            let before = last.replace(scale);
            let (x, y) = gesture.bounding_box_center().unwrap_or(widget.imp().pointer.get());
            let ratio = widget.scale();
            unsafe { ffi::gb_view_pinch(widget.view(), x * ratio, y * ratio, scale / before - 1.0, before != 1.0) };
        }));
        self.add_controller(pinch);

        // A finger on a touchscreen drags the page. The engine lets it glide on after a flick.
        let touch = gtk::GestureDrag::builder().touch_only(true).build();
        let is = |gesture: &gtk::GestureDrag, kind| gesture.current_event().is_some_and(|event| event.event_type() == kind);
        let way = std::rc::Rc::new(RefCell::new(VecDeque::<(u32, f64, f64)>::new()));
        let caught = std::rc::Rc::new(Cell::new(false));
        touch.connect_drag_begin(glib::clone!(#[weak(rename_to = widget)] self, #[strong] way, #[strong] caught, #[strong] pinched, move |gesture, x, y| {
            let imp = widget.imp();
            // A page that came to its end stands still before its time.
            let glides = widget.hold_page();
            caught.set(glides && imp.last_frame.get().is_some_and(|frame| frame.elapsed() < Duration::from_millis(100)));
            imp.hold.take();
            imp.finger_is_down.set(true);
            // The finger that stays after a pinch begins another drag.
            if is(gesture, gdk::EventType::TouchBegin) {
                pinched.set(false);
            }
            imp.pointer.set((x, y));
            // This stops the page.
            widget.send_scroll(0.0, 0.0, true, PRECISE_ONGOING, gdk::ModifierType::empty());
            way.replace(VecDeque::from([(gesture.current_event_time(), 0.0, 0.0)]));
        }));
        touch.connect_drag_update(glib::clone!(#[weak(rename_to = widget)] self, #[strong] way, move |gesture, x, y| {
            let before = way.borrow().back().map_or((0.0, 0.0), |last| (last.1, last.2));
            let now = gesture.current_event_time();
            let mut way = way.borrow_mut();
            way.push_back((now, x, y));
            while way.len() > 2 && now.wrapping_sub(way[0].0) > FLICK_TIME {
                way.pop_front();
            }
            drop(way);
            let imp = widget.imp();
            let moved = x.hypot(y) >= TAP_REACH;
            if moved && matches!(*imp.hold.borrow(), Hold::Field(_)) {
                widget.select_held_word();
            }
            match *imp.hold.borrow() {
                Hold::No => {}
                // The page has no menu here, or is slow.
                Hold::Asked => if !moved { return },
                Hold::Selects => {
                    let (left, top) = gesture.start_point().unwrap_or_default();
                    if imp.pointer.replace((left + x, top + y)) != (left + x, top + y) {
                        widget.send_mouse(2, 0, gdk::ModifierType::empty(), 0);
                    }
                    return;
                }
                Hold::Field(_) | Hold::Done => return,
            }
            if moved {
                imp.hold.take();
            }
            widget.send_scroll(before.0 - x, before.1 - y, true, PRECISE_ONGOING, gdk::ModifierType::empty());
        }));
        touch.connect_drag_end(glib::clone!(#[weak(rename_to = widget)] self, move |gesture, x, y| {
            let end = || widget.send_scroll(0.0, 0.0, true, PRECISE_ENDED, gdk::ModifierType::empty());
            // The engine leaves a page alone that got some momentum from here, even none.
            let rest = || widget.send_scroll(0.0, 0.0, true, PRECISE_MOMENTUM, gdk::ModifierType::empty());
            widget.imp().finger_is_down.set(false);
            if widget.end_hold(is(gesture, gdk::EventType::TouchEnd)) {
                rest();
                return end();
            }
            // It also ends as a second finger comes down.
            if pinched.get() || !is(gesture, gdk::EventType::TouchEnd) {
                rest();
                return end();
            }
            if x.hypot(y) < TAP_REACH {
                rest();
                end();
                widget.grab_focus();
                // A tap on a moving page only stops it.
                if caught.get() {
                    return;
                }
                widget.imp().tapped.set(Some(Instant::now()));
                for kind in [2, 0, 1] {
                    widget.send_mouse(kind, if kind == 2 { 0 } else { 1 }, gdk::ModifierType::empty(), 1);
                }
                widget.keep_keyboard();
                return;
            }
            if !store::flag("touch-momentum", true) {
                rest();
                return end();
            }
            // A finger that rested before it was lifted has no speed left.
            let now = gesture.current_event_time();
            let start = way.borrow().iter().copied().find(|at| now.wrapping_sub(at.0) <= FLICK_TIME);
            let speed = start.filter(|start| now != start.0).map_or((0.0, 0.0), |start| {
                let seconds = now.wrapping_sub(start.0) as f64 / 1000.0;
                ((start.1 - x) / seconds, (start.2 - y) / seconds)
            });
            widget.let_page_go(speed.0, speed.1);
        }));
        self.add_controller(touch);

        let hold = gtk::GestureLongPress::builder().touch_only(true).build();
        hold.connect_pressed(glib::clone!(#[weak(rename_to = widget)] self, move |_, x, y| {
            if widget.view() != 0 {
                widget.imp().pointer.set((x, y));
                widget.ask_what_is_held();
            }
        }));
        self.add_controller(hold);

        let im = gtk::IMMulticontext::new();
        im.connect_commit(glib::clone!(#[weak(rename_to = widget)] self, move |_, text| {
            let imp = widget.imp();
            if imp.im_filtering.get() && !imp.im_composing.get() {
                imp.im_committed.borrow_mut().get_or_insert_default().push_str(text);
            } else {
                unsafe { ffi::gb_view_ime_commit(imp.view.get(), engine::c(text).as_ptr()) };
            }
        }));
        im.connect_preedit_changed(glib::clone!(#[weak(rename_to = widget)] self, move |im| {
            let (text, _, _) = im.preedit_string();
            widget.imp().im_composing.set(!text.is_empty());
            unsafe { ffi::gb_view_ime_preedit(widget.view(), engine::c(&text).as_ptr()) };
        }));
        self.imp().im.replace(Some(im));

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[weak(rename_to = widget)] self, #[upgrade_or] glib::Propagation::Proceed, move |controller, key, code, state| {
            // The engine then gives the mouse back.
            if key == gdk::Key::Escape && widget.imp().fills_screen.get() && !widget.holds_pointer() {
                let _ = widget.activate_action("win.leave-fullscreen", None);
                return glib::Propagation::Stop;
            }
            if widget.view() == 0 || shortcuts::is_reserved(key, state) {
                return glib::Propagation::Proceed;
            }
            if !widget.filter_key(controller, key) {
                widget.send_key(true, key, code, state);
            }
            glib::Propagation::Stop
        }));
        keys.connect_key_released(glib::clone!(#[weak(rename_to = widget)] self, move |controller, key, code, state| {
            if widget.view() != 0 && !widget.filter_key(controller, key) {
                widget.send_key(false, key, code, state);
            }
        }));
        self.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(#[weak(rename_to = widget)] self, move |_| widget.focus_changed(true)));
        focus.connect_leave(glib::clone!(#[weak(rename_to = widget)] self, move |_| widget.focus_changed(false)));
        self.add_controller(focus);
    }

    /// Brings back the keyboard for the text field that the page is in already, unless the tap was for something else.
    fn keep_keyboard(&self) {
        if self.imp().im_enabled.get() {
            glib::timeout_add_local_once(TAP_WAIT, glib::clone!(#[weak(rename_to = widget)] self, move || {
                let imp = widget.imp();
                if let Some(im) = &*imp.im.borrow() && imp.im_enabled.get() && widget.has_focus() {
                    keyboard::show(im);
                }
            }));
        }
    }

    fn focus_changed(&self, focused: bool) {
        let imp = self.imp();
        if imp.view.get() == 0 {
            return;
        }
        if !focused {
            self.take_pointer_back();
        }
        imp.pressed.borrow_mut().clear();
        if let Some(im) = &*imp.im.borrow() {
            if focused && imp.im_enabled.get() {
                im.focus_in();
            } else {
                im.focus_out();
            }
        }
        unsafe { ffi::gb_view_set_focus(imp.view.get(), focused) };
    }
}
