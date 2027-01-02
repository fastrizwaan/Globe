// SPDX-License-Identifier: GPL-3.0-or-later
//! What is shown below a tab under the pointer: its title and site, and what its page looked like unless that can be seen.
use crate::{app, store::Style, tab_list};
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*};
use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

const WIDTH: i32 = 280;
/// In the layouts of Chrome and Edge, where it also begins a bit before the tab.
const CHROME_WIDTH: i32 = 256;
const CHROME_START: i32 = 12;
/// The pointer crosses the space between two tabs in this time, and the card stays.
const LINGER: Duration = Duration::from_millis(100);
/// Between the tab and the card.
const GAP: i32 = 5;

/// How long the pointer has to be on a tab before the card appears. Tabs that are only an icon need it sooner. As in Chrome.
fn delay(width: f32) -> Duration {
    Duration::from_millis(400 + (1000.0 * ((width - 40.0) / 190.0).clamp(0.0, 1.0)) as u64)
}

struct Inner {
    popover: gtk::Popover,
    content: gtk::Box,
    title: gtk::Label,
    site: gtk::Label,
    preview: gtk::Picture,
    /// The tab that it is shown for.
    of: RefCell<glib::WeakRef<gtk::Widget>>,
    hiding: Cell<Option<glib::SourceId>>,
    /// The tab under the pointer, while the card does not show yet.
    waiting: RefCell<Option<(glib::WeakRef<gtk::Widget>, glib::SourceId)>>,
    /// The menu of a tab is open, and would be behind it.
    menu_open: Cell<bool>,
}

#[derive(Clone)]
pub struct TabCard(Rc<Inner>);

impl TabCard {
    pub fn new(bar: &adw::TabBar) -> Self {
        let label = |lines: i32, classes: &[&str]| gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).lines(lines)
            .ellipsize(pango::EllipsizeMode::End).max_width_chars(30).margin_start(12).margin_end(12).css_classes(classes.to_vec()).build();
        let (title, site) = (label(2, &["title"]), label(1, &["caption", "dim-label"]));
        let preview = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).margin_top(12).build();
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(WIDTH).overflow(gtk::Overflow::Hidden).build();
        title.set_margin_top(9);
        site.set_margin_top(3);
        content.append(&title);
        content.append(&site);
        content.append(&preview);
        let popover = gtk::Popover::builder().child(&content).autohide(false).has_arrow(false).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::Start).can_focus(false).can_target(false).css_classes(["tab-card"]).build();
        popover.set_offset(0, GAP);
        popover.set_parent(bar);
        bar.connect_destroy(glib::clone!(#[weak] popover, move |_| popover.unparent()));
        let card = Self(Rc::new(Inner { popover, content, title, site, preview, of: Default::default(), hiding: Default::default(), waiting: Default::default(), menu_open: Default::default() }));

        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        click.connect_pressed({ let weak = Rc::downgrade(&card.0); move |_, _, _, _| if let Some(inner) = weak.upgrade() { TabCard(inner).hide() } });
        bar.add_controller(click);
        if let Some(view) = bar.view() {
            let weak = Rc::downgrade(&card.0);
            view.connect_setup_menu(move |_, page| if let Some(inner) = weak.upgrade() {
                inner.menu_open.set(page.is_some());
                TabCard(inner).hide();
            });
        }
        // It is in the way of someone who types.
        let weak = Rc::downgrade(&card.0);
        bar.connect_realize(move |bar| if let Some(root) = bar.root() {
            let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
            let weak = weak.clone();
            keys.connect_key_pressed(move |_, _, _, _| {
                if let Some(inner) = weak.upgrade() {
                    TabCard(inner).hide();
                }
                glib::Propagation::Proceed
            });
            root.add_controller(keys);
        });
        card
    }

    /// Shows it when the pointer stays on this tab, in place of the tooltip. Once it shows, it follows the pointer at once.
    pub fn watch(&self, tab: &gtk::Widget) {
        tab.set_has_tooltip(false);
        tab.connect_has_tooltip_notify(|tab| if tab.has_tooltip() { tab.set_has_tooltip(false) });
        let card = self.clone();
        tab.connect_state_flags_changed(move |tab, before| {
            let (now, changed) = (tab.state_flags(), tab.state_flags() ^ before);
            let shown = card.0.of.borrow().upgrade().as_ref() == Some(tab);
            if changed.contains(gtk::StateFlags::PRELIGHT) {
                if now.contains(gtk::StateFlags::PRELIGHT) {
                    if card.0.of.borrow().upgrade().is_some() { card.show(tab) } else { card.show_later(tab) }
                } else if shown {
                    card.hide_soon();
                } else if card.0.waiting.borrow().as_ref().is_some_and(|(of, _)| of.upgrade().as_ref() == Some(tab)) {
                    card.stop_waiting();
                }
            } else if changed.contains(gtk::StateFlags::SELECTED) && shown {
                card.show(tab);
            }
        });
        let card = self.clone();
        tab.connect_unmap(move |tab| {
            let is = |of: &glib::WeakRef<gtk::Widget>| of.upgrade().as_ref() == Some(tab);
            let concerned = is(&card.0.of.borrow()) || card.0.waiting.borrow().as_ref().is_some_and(|(of, _)| is(of));
            if concerned {
                card.hide();
            }
        });
    }

    fn show_later(&self, tab: &gtk::Widget) {
        self.stop_waiting();
        let (weak, of) = (Rc::downgrade(&self.0), tab.downgrade());
        let source = glib::timeout_add_local_once(delay(tab.width() as f32), move || if let Some(inner) = weak.upgrade() {
            // It has run, and can't be removed any more.
            let waited = inner.waiting.take();
            if let Some(tab) = waited.and_then(|(of, _)| of.upgrade()) {
                TabCard(inner).show(&tab);
            }
        });
        self.0.waiting.replace(Some((of, source)));
    }
    fn stop_waiting(&self) {
        if let Some((_, source)) = self.0.waiting.take() {
            source.remove();
        }
    }

    fn show(&self, widget: &gtk::Widget) {
        if self.0.menu_open.get() {
            return;
        }
        let Some(page) = widget.find_property("page").and_then(|_| widget.property::<Option<adw::TabPage>>("page")) else { return };
        let Some(tab) = app::tab_with_root(&page.child()) else { return };
        let inner = &self.0;
        let Some(bounds) = inner.popover.parent().and_then(|bar| widget.compute_bounds(&bar)) else { return };
        let style = Style::of(widget);
        let (wide, before) = match style {
            Style::Chrome | Style::Edge => (CHROME_WIDTH, CHROME_START),
            Style::Firefox => (WIDTH, -1),
            Style::Gnome | Style::Safari => (WIDTH, 0),
        };
        // In Firefox there is space around the picture.
        let around = if style == Style::Firefox { 16 } else { 0 };
        inner.preview.set_margin_start(around);
        inner.preview.set_margin_end(around);
        inner.preview.set_margin_bottom(around);
        inner.preview.set_margin_top(if style == Style::Firefox { 8 } else { 12 });
        let sides = if style == Style::Firefox { 23 } else { 12 };
        inner.site.set_margin_top(if style == Style::Firefox { -2 } else { 3 });
        for label in [&inner.title, &inner.site] {
            label.set_margin_start(sides);
            label.set_margin_end(sides);
        }
        let wide = wide - 2 * around;
        inner.content.set_width_request(wide + 2 * around);
        inner.popover.set_offset(if widget.direction() == gtk::TextDirection::Rtl { before } else { -before }, GAP);
        self.stay();
        inner.of.replace(widget.downgrade());
        inner.title.set_label(&tab.display_title());
        let site = tab_list::site(&tab.url.borrow());
        inner.site.set_visible(!site.is_empty());
        inner.site.set_label(&site);
        let preview = if page.is_selected() { None } else { tab.page.frame().and_then(|(texture, width, height)| preview(&texture, width, height, wide as f32)) };
        inner.preview.set_visible(preview.is_some());
        inner.preview.set_paintable(preview.as_ref());
        // The space below the text belongs to the picture, if there is one.
        inner.title.set_margin_bottom(if preview.is_none() && site.is_empty() { 9 } else { 0 });
        inner.site.set_margin_bottom(if preview.is_none() { 9 } else { 0 });
        inner.popover.set_pointing_to(Some(&gdk::Rectangle::new(bounds.x() as i32, bounds.y() as i32, bounds.width() as i32, bounds.height() as i32)));
        inner.popover.popup();
        // Its size may be another one than for the tab before.
        inner.popover.present();
    }

    fn stay(&self) {
        if let Some(hiding) = self.0.hiding.take() {
            hiding.remove();
        }
    }
    fn hide(&self) {
        self.stay();
        self.stop_waiting();
        self.0.of.take();
        self.0.popover.popdown();
        // The page needs its buffer back to paint again.
        self.0.preview.set_paintable(gdk::Paintable::NONE);
    }
    fn hide_soon(&self) {
        self.stay();
        let weak = Rc::downgrade(&self.0);
        self.0.hiding.set(Some(glib::timeout_add_local_once(LINGER, move || if let Some(inner) = weak.upgrade() {
            // It has run, and can't be removed any more.
            inner.hiding.take().map(std::mem::forget);
            TabCard(inner).hide();
        })));
    }
}

/// The top of the page, made smaller.
fn preview(texture: &gdk::Texture, width: i32, height: i32, wide: f32) -> Option<gdk::Paintable> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let scale = wide / width as f32;
    let shown = graphene::Rect::new(0.0, 0.0, wide, (height as f32 * scale).min((wide * 9.0 / 16.0).ceil()));
    let snapshot = gtk::Snapshot::new();
    snapshot.push_clip(&shown);
    snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Trilinear, &graphene::Rect::new(0.0, 0.0, texture.width() as f32 * scale, texture.height() as f32 * scale));
    snapshot.pop();
    snapshot.to_paintable(Some(&graphene::Size::new(shown.width(), shown.height())))
}
