// SPDX-License-Identifier: GPL-3.0-or-later
//! The row of tabs at the top of the window, as Chrome has it: the tabs have a certain width while there is room for that, and the
//! button for a new one follows the last of them.
use adw::{prelude::*, subclass::prelude::*};
use crate::store::Style;
use gtk::{gio, glib};

/// How wide tabs are while there is room.
fn tab_width(style: Style) -> i32 {
    match style {
        Style::Edge => 237,
        Style::Firefox => 222,
        _ => 236,
    }
}
const PINNED: i32 = 40;
/// The space at both ends, for the curves of the first and the last tab.
const ENDS: i32 = 20;
/// Firefox leaves some space on both sides of the address: this part of what there is, up to a limit.
const GAP: (f64, i32) = (0.097, 115);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Follow;

    #[glib::object_subclass]
    impl ObjectSubclass for Follow {
        const NAME: &'static str = "GlobeTabStripLayout";
        type Type = super::Follow;
        type ParentType = gtk::LayoutManager;
    }
    impl ObjectImpl for Follow {}
    impl LayoutManagerImpl for Follow {
        fn measure(&self, row: &gtk::Widget, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let sizes = [row.first_child(), row.last_child()].map(|child| child.map_or((0, 0), |child| {
                let (minimum, natural, _, _) = child.measure(orientation, -1);
                (minimum, natural)
            }));
            if orientation == gtk::Orientation::Vertical {
                return (sizes[0].0.max(sizes[1].0), sizes[0].1.max(sizes[1].1), -1, -1);
            }
            let minimum = sizes[0].0 + sizes[1].0;
            (minimum, minimum.max(wanted(row) + sizes[1].1), -1, -1)
        }

        fn allocate(&self, row: &gtk::Widget, width: i32, height: i32, _: i32) {
            let (Some(bar), Some(button)) = (row.first_child(), row.last_child()) else { return };
            let line = bar.next_sibling().filter(|line| line != &button);
            let button_width = button.measure(gtk::Orientation::Horizontal, -1).1;
            let least = bar.measure(gtk::Orientation::Horizontal, -1).0;
            let bar_width = wanted(row).min(width - button_width).max(least);
            let rtl = row.direction() == gtk::TextDirection::Rtl;
            let place = |x: i32, width: i32| gtk::Allocation::new(if rtl { row.width() - x - width } else { x }, 0, width, height);
            bar.size_allocate(&place(0, bar_width), -1);
            button.size_allocate(&place(bar_width, button_width), -1);
            if let Some(line) = line {
                let line_place = if Style::of(row) == Style::Edge { place(bar_width - ENDS / 2, 1) } else { place(bar_width - ENDS / 2 + 2, 2) };
                line.size_allocate(&line_place, -1);
            }
        }
    }

    #[derive(Default)]
    pub struct Fill;

    #[glib::object_subclass]
    impl ObjectSubclass for Fill {
        const NAME: &'static str = "GlobeFillLayout";
        type Type = super::Fill;
        type ParentType = gtk::LayoutManager;
    }
    impl ObjectImpl for Fill {}
    impl LayoutManagerImpl for Fill {
        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (minimum, natural, _, _) = widget.first_child().map_or((0, 0, -1, -1), |child| child.measure(orientation, for_size));
            (minimum, if orientation == gtk::Orientation::Horizontal { natural.max(10000) } else { natural }, -1, -1)
        }
        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            if let Some(child) = widget.first_child() {
                let gap = if Style::of(widget) == Style::Firefox { ((width as f64 * GAP.0) as i32).min(GAP.1) } else { 0 };
                child.size_allocate(&gtk::Allocation::new(gap, 0, width - 2 * gap, height), baseline);
            }
        }
    }

    /// The width of all tabs.
    fn wanted(row: &gtk::Widget) -> i32 {
        let Some(view) = row.first_child().and_downcast::<adw::TabBar>().and_then(|bar| bar.view()) else { return 0 };
        (view.n_pages() - view.n_pinned_pages()) * tab_width(Style::of(row)) + view.n_pinned_pages() * PINNED + ENDS
    }
}

glib::wrapper! {
    /// For a box with one child that takes all the width there is. A header bar would rather have it in the middle.
    pub struct Fill(ObjectSubclass<imp::Fill>) @extends gtk::LayoutManager;
}
glib::wrapper! {
    pub struct Follow(ObjectSubclass<imp::Follow>) @extends gtk::LayoutManager;
}

pub struct TabStrip {
    pub root: gtk::Box,
    /// The buttons of the window at both ends.
    controls: [gtk::WindowControls; 2],
    /// The buttons in each of these, which GTK makes anew when the window is maximized, for example.
    _buttons: [gio::ListModel; 2],
    tabs: gtk::Box,
    /// Between the last tab and the button, unless that tab is the one that is shown.
    line: gtk::Separator,
}

impl TabStrip {
    pub fn new(view: &adw::TabView) -> Self {
        let controls = [gtk::PackType::Start, gtk::PackType::End].map(gtk::WindowControls::new);
        let tabs = gtk::Box::builder().hexpand(true).build();
        tabs.set_layout_manager(Some(glib::Object::new::<Follow>()));
        for property in ["n-pages", "n-pinned-pages"] {
            view.connect_notify_local(Some(property), glib::clone!(#[weak] tabs, move |_, _| tabs.queue_resize()));
        }
        let line = gtk::Separator::new(gtk::Orientation::Vertical);
        let update = glib::clone!(#[weak] line, #[weak] tabs, move |view: &adw::TabView| {
            line.set_opacity(if view.selected_page().is_some_and(|page| view.page_position(&page) == view.n_pages() - 1) { 0.0 } else { 1.0 });
            if view.n_pinned_pages() > 0 { tabs.add_css_class("with-pinned") } else { tabs.remove_css_class("with-pinned") }
        });
        for property in ["n-pages", "n-pinned-pages", "selected-page"] {
            view.connect_notify_local(Some(property), { let update = update.clone(); move |view, _| update(view) });
        }
        view.connect_page_reordered(move |view, _, _| update(view));
        let root = gtk::Box::builder().css_classes(["tab-strip"]).visible(false).build();
        root.append(&controls[0]);
        root.append(&tabs);
        root.append(&controls[1]);
        let buttons = controls.clone().map(|controls| {
            let buttons = controls.observe_children();
            buttons.connect_items_changed(glib::clone!(#[weak] controls, move |_, _, _, added| if added > 0 {
                dress(&controls, Style::of(&controls));
            }));
            buttons
        });
        Self { root, controls, _buttons: buttons, tabs, line }
    }

    pub fn set_style(&self, style: Style) {
        self.controls.iter().for_each(|controls| dress(controls, style));
    }
    pub fn show_controls(&self, show: bool) {
        self.controls.iter().for_each(|controls| controls.set_visible(show));
    }

    /// Takes in what is somewhere else otherwise.
    pub fn fill(&self, list: &impl IsA<gtk::Widget>, bar: &adw::TabBar, new_tab: &gtk::Button) {
        self.root.insert_child_after(list, Some(&self.controls[0]));
        self.tabs.append(bar);
        self.tabs.append(&self.line);
        self.tabs.append(new_tab);
    }
    /// Takes the button for the list of tabs back.
    pub fn take_list(&self, list: &impl IsA<gtk::Widget>, end: bool) {
        self.root.append(list);
        self.put_list(list, end);
    }
    /// Puts the button for the list of tabs before the tabs or after them.
    pub fn put_list(&self, list: &impl IsA<gtk::Widget>, end: bool) {
        self.root.reorder_child_after(list, Some(if end { self.tabs.upcast_ref::<gtk::Widget>() } else { self.controls[0].upcast_ref() }));
    }
    pub fn empty(&self, list: &impl IsA<gtk::Widget>, bar: &adw::TabBar, new_tab: &gtk::Button) {
        self.root.remove(list);
        self.tabs.remove(bar);
        self.tabs.remove(&self.line);
        self.tabs.remove(new_tab);
    }
}

/// The buttons of the window for a place that is not a header bar. They follow the style.
pub fn window_controls(side: gtk::PackType) -> gtk::WindowControls {
    let controls = gtk::WindowControls::new(side);
    controls.add_css_class("side-controls");
    let buttons = controls.observe_children();
    buttons.connect_items_changed(glib::clone!(#[weak] controls, move |_, _, _, added| if added > 0 { dress(&controls, Style::of(&controls)) }));
    // The list reports changes for as long as someone has it.
    controls.connect_destroy(move |_| { let _ = &buttons; });
    controls
}

/// The style of Edge has the thin signs of Windows on the buttons of the window.
pub fn dress(controls: &gtk::WindowControls, style: Style) {
    const EDGE: &str = "globe-edge-";
    for button in std::iter::successors(controls.first_child(), |button| button.next_sibling()) {
        let Some(image) = button.first_child().and_downcast::<gtk::Image>() else { continue };
        let Some(name) = image.icon_name() else { continue };
        let plain = name.strip_prefix(EDGE).unwrap_or(&name);
        if plain.starts_with("window-") {
            let wanted = if style == Style::Edge { format!("{EDGE}{plain}") } else { plain.to_owned() };
            if wanted != name {
                image.set_icon_name(Some(&wanted));
            }
        }
    }
}
