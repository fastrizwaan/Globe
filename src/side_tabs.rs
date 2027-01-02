// SPDX-License-Identifier: GPL-3.0-or-later
//! The tabs of a window below each other at its side, which all styles can have. The sidebar is open beside the toolbar, or a rail of
//! icons below it that can widen over the page while the pointer is there. It can also have the address and all the buttons, which go
//! back to the toolbar when it is a rail.
use crate::{app, menu, shortcuts, store, tab_drag, tab_strip, window::Window};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

const WIDTH: i64 = 240;
const LEAST_WIDTH: i32 = 190;
pub const RAIL: i32 = 46;
/// The pointer often only passes by.
const WIDENS: Duration = Duration::from_millis(200);
/// Until a new row has its place.
const SETTLES: Duration = Duration::from_millis(60);
const SHRINKS: Duration = Duration::from_millis(300);

/// Where the tabs are, whatever the style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Top,
    Side,
    /// Beside the page with everything else.
    All,
}
impl Place {
    pub const ALL: [Place; 3] = [Place::Top, Place::Side, Place::All];
    fn name(self) -> &'static str {
        match self {
            Place::Top => "top",
            Place::Side => "side",
            Place::All => "sidebar",
        }
    }
    pub fn chosen() -> Self {
        let name = store::text("tabs-place");
        Self::ALL.into_iter().find(|place| Some(place.name()) == name.as_deref()).unwrap_or(Place::Top)
    }
    pub fn choose(self) {
        store::set("tabs-place", self.name());
    }
}

/// How a window has its sidebar now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shape {
    #[default]
    Hidden,
    /// Whether everything is in it.
    Open(bool),
    Rail(bool),
}

pub struct Inner {
    pub root: adw::Clamp,
    /// The buttons of the window at both ends of the first row.
    controls: [gtk::WindowControls; 2],
    /// Has the button for the list of tabs, between the buttons of the window.
    pub head: gtk::Box,
    head_row: gtk::WindowHandle,
    /// For the first buttons of the toolbar, the address, and the other buttons.
    pub nav: gtk::Box,
    pub address: gtk::Box,
    pub foot: gtk::Box,
    /// The buttons that open and close it: in its first row and in its last one.
    toggles: [gtk::Button; 2],
    bookmarks: gtk::Button,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    new_tab: gtk::Button,
    new_tab_label: gtk::Label,
    handle: gtk::Separator,
    view: adw::TabView,
    shape: Cell<Shape>,
    /// The rail is as wide as the open sidebar for now.
    wide: Cell<bool>,
    /// Something that belongs to it is in use, so that it stays wide.
    busy: Cell<bool>,
    inside: Cell<bool>,
    /// Counts the changes that the pointer asks for, so that only the last one happens.
    asked: Cell<u32>,
    /// The row that shows where a dragged tab would go.
    mark: RefCell<Option<gtk::ListBoxRow>>,
}

#[derive(Clone)]
pub struct SideTabs(Rc<Inner>);
impl std::ops::Deref for SideTabs {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

/// A button that says its name and its keys, as they are at the time.
pub fn button(icon: &str, name: &'static str, action: &'static str) -> gtk::Button {
    let button = gtk::Button::builder().icon_name(icon).action_name(action).has_tooltip(true).focus_on_click(false).css_classes(["flat"]).build();
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button.connect_query_tooltip(move |_, _, _, _, tooltip| {
        let keys = shortcuts::keys_of(action).first().and_then(|key| gtk::accelerator_parse(key)).map(|(key, state)| gtk::accelerator_get_label(key, state));
        tooltip.set_text(Some(&keys.map_or_else(|| name.to_owned(), |keys| format!("{name}  {keys}"))));
        true
    });
    button
}
/// Whether the rail widens under the pointer, as in Chrome.
pub fn widens() -> bool {
    store::flag("tabs-sidebar-widens", true)
}
/// Opens and closes the sidebar. Its menu has what else can be chosen about it.
pub fn toggle_button() -> gtk::Button {
    let button = button("sidebar-show-symbolic", "Tab Sidebar", "win.tab-sidebar");
    menu::context(&button, || {
        let place = |place: Place| Box::new(move || {
            place.choose();
            app::windows().iter().for_each(Window::lay_out);
        }) as Box<dyn Fn()>;
        let on = widens();
        let other = if Place::chosen() == Place::All { ("Only _Tabs in the Sidebar", place(Place::Side)) } else { ("_Everything in the Sidebar", place(Place::All)) };
        vec![
            vec![(if on { "Do Not _Expand on Hover" } else { "_Expand on Hover" }, Box::new(move || store::set("tabs-sidebar-widens", !on)) as Box<dyn Fn()>)],
            vec![other, ("Tabs at the To_p", place(Place::Top))],
        ]
    });
    button
}

/// What a row is made of.
struct Parts {
    icon: gtk::Image,
    spinner: adw::Spinner,
    sound: gtk::Button,
    title: gtk::Label,
    close: gtk::Button,
}
fn parts(row: &gtk::ListBoxRow) -> Option<Parts> {
    let mut parts = std::iter::successors(row.child()?.first_child(), |child| child.next_sibling());
    Some(Parts {
        icon: parts.next()?.downcast().ok()?, spinner: parts.next()?.downcast().ok()?, sound: parts.next()?.downcast().ok()?,
        title: parts.next()?.downcast().ok()?, close: parts.next()?.downcast().ok()?,
    })
}

impl SideTabs {
    pub fn new(view: &adw::TabView) -> Self {
        let row = |class: &str| gtk::Box::builder().spacing(4).css_classes([class]).build();
        let controls = [gtk::PackType::Start, gtk::PackType::End].map(tab_strip::window_controls);
        let toggles = [toggle_button(), toggle_button()];
        let (head, first) = (row("side-head"), row("side-first"));
        first.append(&controls[0]);
        head.set_hexpand(true);
        first.append(&head);
        first.append(&toggles[0]);
        first.append(&controls[1]);
        let head_row = gtk::WindowHandle::builder().child(&first).build();
        let (nav, address, foot) = (row("side-nav"), row("side-address"), row("side-foot"));
        let bookmarks = button("non-starred-symbolic", "Bookmarks", "win.bookmarks");
        let last = gtk::Box::builder().spacing(4).css_classes(["side-last"]).build();
        last.append(&foot);
        last.append(&bookmarks);
        last.append(&toggles[1]);

        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["side-list"]).build();
        list.update_property(&[gtk::accessible::Property::Label("Tabs")]);
        let new_tab = button("list-add-symbolic", "New Tab", "win.new-tab");
        let new_tab_label = gtk::Label::builder().label("New Tab").xalign(0.0).hexpand(true).build();
        let inside = gtk::Box::builder().spacing(9).build();
        inside.append(&gtk::Image::from_icon_name("list-add-symbolic"));
        inside.append(&new_tab_label);
        new_tab.set_child(Some(&inside));
        new_tab.add_css_class("side-new");
        let tabs = gtk::Box::new(gtk::Orientation::Vertical, 0);
        tabs.append(&list);
        tabs.append(&new_tab);
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&tabs).build();

        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        column.append(&head_row);
        column.append(&nav);
        column.append(&address);
        column.append(&scroll);
        column.append(&last);
        let handle = gtk::Separator::builder().orientation(gtk::Orientation::Vertical).css_classes(["tab-side-handle"]).build();
        let whole = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        whole.append(&column);
        whole.append(&handle);
        // Long titles must not make it wider.
        let root = adw::Clamp::builder().child(&whole).unit(adw::LengthUnit::Px).hexpand(false).css_classes(["tab-side"]).build();
        let this = Self(Rc::new(Inner {
            root, controls, head, head_row, nav, address, foot, toggles, bookmarks, list, scroll, new_tab, new_tab_label, handle, view: view.clone(),
            shape: Default::default(), wide: Default::default(), busy: Default::default(), inside: Default::default(), asked: Default::default(), mark: Default::default(),
        }));
        this.connect();
        this
    }

    fn weakly<A>(&self, run: impl Fn(&SideTabs, A) + 'static) -> impl Fn(A) + 'static {
        let weak = Rc::downgrade(&self.0);
        move |argument| if let Some(inner) = weak.upgrade() {
            run(&SideTabs(inner), argument)
        }
    }

    fn connect(&self) {
        let weak = Rc::downgrade(&self.0);
        self.list.bind_model(Some(&self.view.pages()), move |page| {
            let page = page.downcast_ref::<adw::TabPage>().expect("the model has pages");
            let row = row();
            if let Some(this) = weak.upgrade().map(SideTabs) {
                this.connect_row(&row, page);
                this.fill(&row, page);
            }
            row.upcast()
        });
        let weak = Rc::downgrade(&self.0);
        self.list.connect_row_activated(move |_, row| if let Some(this) = weak.upgrade().map(SideTabs) && let Some(page) = this.page(row) {
            this.view.set_selected_page(&page);
            if let Some(tab) = app::tab_with_root(&page.child()) {
                tab.focus();
            }
        });
        let selected = self.weakly(|this, ()| {
            this.fill_all();
            // Its row may have been added just now, and has no place yet.
            let show = this.weakly(|this, ()| this.show_selected());
            glib::timeout_add_local_once(SETTLES, move || show(()));
        });
        self.view.connect_selected_page_notify(move |_| selected(()));
        let pinned = self.weakly(|this, ()| this.fill_all());
        self.view.connect_n_pinned_pages_notify(move |_| pinned(()));

        let motion = gtk::EventControllerMotion::new();
        let (entered, left) = (self.weakly(|this, ()| this.pointer(true)), self.weakly(|this, ()| this.pointer(false)));
        motion.connect_enter(move |_, _, _| entered(()));
        motion.connect_leave(move |_| left(()));
        self.root.add_controller(motion);
        self.connect_handle();
        self.connect_drop();
    }

    fn page(&self, row: &gtk::ListBoxRow) -> Option<adw::TabPage> {
        (0..self.view.n_pages()).contains(&row.index()).then(|| self.view.nth_page(row.index()))
    }
    fn row_of(&self, page: &adw::TabPage) -> Option<gtk::ListBoxRow> {
        (0..self.view.n_pages()).find(|index| self.view.nth_page(*index) == *page).and_then(|index| self.list.row_at_index(index))
    }
    fn is_compact(&self) -> bool {
        matches!(self.shape.get(), Shape::Rail(_)) && !self.wide.get()
    }

    /// Shows what has changed about a tab.
    pub fn update(&self, page: &adw::TabPage) {
        if let Some(row) = self.row_of(page) {
            self.fill(&row, page);
        }
    }
    fn fill_all(&self) {
        for index in 0..self.view.n_pages() {
            if let Some(row) = self.list.row_at_index(index) {
                self.fill(&row, &self.view.nth_page(index));
            }
        }
    }
    fn fill(&self, row: &gtk::ListBoxRow, page: &adw::TabPage) {
        let Some(parts) = parts(row) else { return };
        let compact = self.is_compact();
        let title = page.title();
        row.update_property(&[gtk::accessible::Property::Label(&title)]);
        parts.title.set_text(&title);
        parts.title.set_visible(!compact);
        if let Some(icon) = page.icon() {
            parts.icon.set_from_gicon(&icon);
        }
        let sound = page.indicator_icon();
        if let Some(icon) = &sound {
            parts.sound.set_child(Some(&gtk::Image::from_gicon(icon)));
            parts.sound.set_tooltip_text(Some(&page.indicator_tooltip()));
        }
        parts.sound.set_visible(sound.is_some());
        // In the rail, there is only room for one of them.
        let covered = compact && sound.is_some();
        parts.spinner.set_visible(page.is_loading() && !covered);
        parts.icon.set_visible(!page.is_loading() && !covered);
        // A pinned tab does not close by accident.
        parts.close.set_visible(!compact && !page.is_pinned());
        row.child().expect("it has parts").set_halign(if compact { gtk::Align::Center } else { gtk::Align::Fill });
        for (class, on) in [("shown", page.is_selected()), ("pinned", page.is_pinned())] {
            if on { row.add_css_class(class) } else { row.remove_css_class(class) }
        }
    }

    fn show_selected(&self) {
        let Some(row) = self.view.selected_page().and_then(|page| self.row_of(&page)) else { return };
        let Some(bounds) = self.list.parent().and_then(|inside| row.compute_bounds(&inside)) else { return };
        if bounds.height() > 0.0 {
            self.scroll.vadjustment().clamp_page(bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
        }
    }

    fn connect_row(&self, row: &gtk::ListBoxRow, page: &adw::TabPage) {
        let Some(parts) = parts(row) else { return };
        // Only what cannot be read is told.
        row.set_has_tooltip(true);
        row.connect_query_tooltip(glib::clone!(#[weak(rename_to = title)] parts.title, #[upgrade_or] false, move |_, _, _, _, tooltip| {
            tooltip.set_text(Some(&title.text()));
            !title.is_visible() || title.layout().is_ellipsized()
        }));
        let (view, page) = (self.view.downgrade(), page.downgrade());
        let close = { let (view, page) = (view.clone(), page.clone()); move || if let (Some(view), Some(page)) = (view.upgrade(), page.upgrade()) { view.close_page(&page) } };
        parts.close.connect_clicked({ let close = close.clone(); move |_| close() });
        parts.sound.connect_clicked({ let (view, page) = (view.clone(), page.clone()); move |_| if let (Some(view), Some(page)) = (view.upgrade(), page.upgrade()) {
            view.emit_by_name::<()>("indicator-activated", &[&page]);
        } });
        let middle = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
        middle.connect_released(move |_, _, _, _| close());
        row.add_controller(middle);

        let menu = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let open = self.weakly({ let page = page.clone(); move |this, (row, x, y): (gtk::Widget, f64, f64)| if let Some(page) = page.upgrade() { this.open_menu(&row, &page, x, y) } });
        let open = Rc::new(open);
        menu.connect_pressed({ let open = open.clone(); move |click, _, x, y| if let Some(row) = click.widget() {
            click.set_state(gtk::EventSequenceState::Claimed);
            open((row, x, y));
        } });
        row.add_controller(menu);
        let hold = gtk::GestureLongPress::builder().touch_only(true).build();
        hold.connect_pressed(move |hold, x, y| if let Some(row) = hold.widget() {
            hold.set_state(gtk::EventSequenceState::Claimed);
            open((row, x, y));
        });
        row.add_controller(hold);

        let drag = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
        drag.connect_prepare({ let page = page.clone(); move |_, _, _| Some(gdk::ContentProvider::for_value(&page.upgrade()?.to_value())) });
        let busy = Rc::new(self.weakly(|this, busy: bool| this.set_busy(busy)));
        drag.connect_drag_begin({ let busy = busy.clone(); move |source, _| {
            busy(true);
            if let Some(row) = source.widget() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row)).current_image()), 12, 12);
            }
        } });
        drag.connect_drag_end(move |_, _, _| busy(false));
        // Where nobody takes it, the tab gets a window of its own.
        drag.connect_drag_cancel(move |source, _, _| {
            let window = source.widget().and_then(|row| Window::of(&row));
            let (Some(window), Some(page)) = (window, page.upgrade()) else { return false };
            if !tab_drag::ended_outside() || window.tabs.n_pages() < 2 {
                return false;
            }
            glib::idle_add_local_once(move || if let Some(tab) = app::tab_with_root(&page.child()) {
                let new = app::new_empty_window(window.private);
                window.move_tab(&tab, &new, 0);
                new.present();
            });
            true
        });
        row.add_controller(drag);
    }

    fn open_menu(&self, row: &gtk::Widget, page: &adw::TabPage, x: f64, y: f64) {
        let Some(point) = row.compute_point(&self.root, &gtk::graphene::Point::new(x as f32, y as f32)) else { return };
        // As the bar of libadwaita does it, so that the actions know their tab.
        self.view.emit_by_name::<()>("setup-menu", &[&Some(page)]);
        let menu = gtk::PopoverMenu::builder().has_arrow(false).halign(gtk::Align::Start).pointing_to(&gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)).build();
        menu.set_parent(&self.root);
        menu.set_menu_model(self.view.menu_model().as_ref());
        self.set_busy(true);
        let closed = Rc::new(self.weakly(|this, menu: gtk::PopoverMenu| {
            menu.unparent();
            this.view.emit_by_name::<()>("setup-menu", &[&None::<adw::TabPage>]);
            this.set_busy(false);
        }));
        // The chosen action only runs after this.
        menu.connect_closed(move |menu| { let (menu, closed) = (menu.clone(), closed.clone()); glib::idle_add_local_once(move || closed(menu)); });
        menu.popup();
    }

    /// The pointer came or left.
    fn pointer(&self, inside: bool) {
        self.inside.set(inside);
        self.follow_pointer();
    }
    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.follow_pointer();
    }
    fn follow_pointer(&self) {
        let number = self.asked.get().wrapping_add(1);
        self.asked.set(number);
        let wide = self.inside.get() || self.busy.get();
        if !matches!(self.shape.get(), Shape::Rail(_)) || wide == self.wide.get() || (wide && (self.busy.get() || !widens())) {
            return;
        }
        let change = self.weakly(move |this, ()| if this.asked.get() == number { this.set_wide(wide) });
        glib::timeout_add_local_once(if wide { WIDENS } else { SHRINKS }, move || change(()));
    }
    /// Shows the titles in the rail, over the page.
    pub fn set_wide(&self, wide: bool) {
        self.wide.set(wide && matches!(self.shape.get(), Shape::Rail(_)));
        self.arrange();
    }
    pub fn is_wide(&self) -> bool {
        self.wide.get()
    }

    pub fn shape(&self) -> Shape {
        self.shape.get()
    }
    pub fn set_shape(&self, shape: Shape) {
        self.shape.set(shape);
        self.wide.set(false);
        self.arrange();
    }
    fn arrange(&self) {
        let (shape, compact) = (self.shape.get(), self.is_compact());
        let (open, all) = (matches!(shape, Shape::Open(_)), matches!(shape, Shape::Open(true) | Shape::Rail(true)));
        self.head_row.set_visible(open);
        self.toggles[0].set_visible(shape == Shape::Open(false));
        self.controls[1].set_visible(shape == Shape::Open(true));
        self.nav.set_visible(shape == Shape::Open(true));
        self.address.set_visible(shape == Shape::Open(true));
        let last = self.toggles[1].parent().and_downcast::<gtk::Box>().expect("it is in the last row");
        last.set_visible(all);
        last.set_orientation(if open { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
        last.set_halign(if open { gtk::Align::Fill } else { gtk::Align::Start });
        self.foot.set_visible(open);
        self.foot.set_hexpand(open);
        self.bookmarks.set_visible(!open);
        self.handle.set_cursor_from_name((!compact).then_some("col-resize"));
        // Chrome only has the sign on it, in the middle.
        let plain = store::style() == store::Style::Chrome;
        self.new_tab_label.set_visible(!compact && !plain);
        self.new_tab.child().expect("it has a sign").set_halign(if compact || plain { gtk::Align::Center } else { gtk::Align::Fill });
        for (class, on) in [("compact", compact), ("wide", self.wide.get())] {
            if on { self.root.add_css_class(class) } else { self.root.remove_css_class(class) }
        }
        let most = self.root.root().map_or(0, |root| root.width() / 2).max(LEAST_WIDTH);
        let width = if compact { RAIL } else { (store::number("tabs-sidebar-width", WIDTH) as i32).clamp(LEAST_WIDTH, most.max(WIDTH as i32)) };
        self.root.set_width_request(width);
        self.root.set_maximum_size(width);
        self.root.set_tightening_threshold(width);
        self.root.set_halign(gtk::Align::Start);
        self.fill_all();
        self.show_selected();
    }
    pub fn set_style(&self, style: store::Style) {
        self.controls.iter().for_each(|controls| tab_strip::dress(controls, style));
    }

    fn connect_handle(&self) {
        let drag = gtk::GestureDrag::new();
        let start = Rc::new(Cell::new((0, 0.0)));
        // The handle moves along with the pointer, so only a place in the window tells how far that went.
        let pointer = |drag: &gtk::GestureDrag| drag.current_event().and_then(|event| event.position()).map(|position| position.0);
        let begin = self.weakly({ let start = start.clone(); move |this, x: f64| start.set((this.root.width(), x)) });
        let weak = Rc::downgrade(&self.0);
        drag.connect_drag_begin(move |drag, _, _| {
            // The rail has one width.
            if weak.upgrade().is_some_and(|inner| SideTabs(inner).is_compact()) {
                drag.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            drag.set_state(gtk::EventSequenceState::Claimed);
            begin(pointer(drag).unwrap_or(0.0));
        });
        let update = self.weakly(move |this, x: f64| {
            let way = if this.root.direction() == gtk::TextDirection::Rtl { start.get().1 - x } else { x - start.get().1 };
            store::set("tabs-sidebar-width", (start.get().0 as i64 + way as i64).clamp(LEAST_WIDTH as i64, 600));
            this.arrange();
        });
        drag.connect_drag_update(move |drag, _, _| if let Some(x) = pointer(drag) { update(x) });
        self.handle.add_controller(drag);
    }

    fn unmark(&self) {
        if let Some(row) = self.mark.take() {
            row.remove_css_class("drop-before");
            row.remove_css_class("drop-after");
        }
    }
    /// The place in the list that is next to the pointer: a row, and whether it is after that.
    fn place_at(&self, y: f64) -> Option<(gtk::ListBoxRow, bool)> {
        let y = self.scroll.compute_point(&self.list, &gtk::graphene::Point::new(0.0, y as f32))?.y();
        let row = self.list.row_at_y(y as i32).or_else(|| self.list.row_at_index(if y < 0.0 { 0 } else { self.view.n_pages() - 1 }))?;
        let bounds = row.compute_bounds(&self.list)?;
        Some((row, y > bounds.y() + bounds.height() / 2.0))
    }
    /// Takes tabs of this window and of others, also in the space below the last one.
    fn connect_drop(&self) {
        let drop = gtk::DropTarget::new(adw::TabPage::static_type(), gdk::DragAction::MOVE);
        let weak = Rc::downgrade(&self.0);
        drop.connect_motion(move |_, _, y| {
            if let Some(this) = weak.upgrade().map(SideTabs) {
                this.unmark();
                if let Some((row, after)) = this.place_at(y) {
                    row.add_css_class(if after { "drop-after" } else { "drop-before" });
                    this.mark.replace(Some(row));
                }
            }
            gdk::DragAction::MOVE
        });
        let left = self.weakly(|this, ()| this.unmark());
        drop.connect_leave(move |_| left(()));
        let weak = Rc::downgrade(&self.0);
        drop.connect_drop(move |_, value, _, y| {
            let (Some(this), Ok(page)) = (weak.upgrade().map(SideTabs), value.get::<adw::TabPage>()) else { return false };
            this.unmark();
            let Some((target, from)) = Window::of(&this.root).zip(tab_drag::window_of(&page)) else { return false };
            let Some(tab) = app::tab_with_root(&page.child()).filter(|_| from.private == target.private) else { return false };
            let mut index = this.place_at(y).map_or(i32::MAX, |(row, after)| row.index() + i32::from(after));
            if from == target && from.tabs.page_position(&page) < index {
                index -= 1;
            }
            // The row that is dragged goes away with this, which the drag must not notice before it is over.
            glib::idle_add_local_once(move || {
                from.move_tab(&tab, &target, index);
                if from != target {
                    target.tabs.set_selected_page(&page);
                    target.window.present();
                }
            });
            true
        });
        self.scroll.add_controller(drop);
    }
}

fn row() -> gtk::ListBoxRow {
    let small = |icon: &str, tooltip: &str, class: &str| gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).valign(gtk::Align::Center).focus_on_click(false).css_classes(["flat", "circular", class]).build();
    let content = gtk::Box::builder().spacing(9).build();
    content.append(&gtk::Image::builder().pixel_size(16).build());
    content.append(&adw::Spinner::builder().width_request(16).height_request(16).visible(false).build());
    content.append(&small("audio-volume-high-symbolic", "Mute", "sound"));
    content.append(&gtk::Label::builder().xalign(0.0).hexpand(true).single_line_mode(true).ellipsize(gtk::pango::EllipsizeMode::End).build());
    content.append(&small("window-close-symbolic", "Close Tab", "close"));
    gtk::ListBoxRow::builder().child(&content).focus_on_click(false).css_classes(["side-tab"]).build()
}
