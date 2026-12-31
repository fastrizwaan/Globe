// SPDX-License-Identifier: GPL-3.0-or-later
//! The bar with the bookmarks below the address. Those that it has no room for are in a list at its end.
use crate::{app, menu, start_page, store::{self, Page}, window::Window};
use adw::{prelude::*, subclass::prelude::*};
use gtk::{gdk, glib};

/// How many characters of a name are shown.
const NAME_WIDTH: i32 = 20;
const GAP: i32 = 2;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Fit;

    #[glib::object_subclass]
    impl ObjectSubclass for Fit {
        const NAME: &'static str = "GlobeBookmarksBarLayout";
        type Type = super::Fit;
        type ParentType = gtk::LayoutManager;
    }
    impl ObjectImpl for Fit {}
    impl LayoutManagerImpl for Fit {
        fn measure(&self, bar: &gtk::Widget, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let sizes: Vec<_> = children(bar).iter().map(|child| child.measure(orientation, -1)).collect();
            if orientation == gtk::Orientation::Vertical {
                return (sizes.iter().map(|size| size.0).max().unwrap_or(0), sizes.iter().map(|size| size.1).max().unwrap_or(0), -1, -1);
            }
            // The last one is the button for the rest.
            (sizes.last().map_or(0, |size| size.0), sizes.iter().map(|size| size.1 + GAP).sum(), -1, -1)
        }

        fn allocate(&self, bar: &gtk::Widget, width: i32, height: i32, _: i32) {
            let children = children(bar);
            let Some((more, items)) = children.split_last() else { return };
            let size = |child: &gtk::Widget| child.measure(gtk::Orientation::Horizontal, -1).1;
            let widths: Vec<i32> = items.iter().map(size).collect();
            let shown = super::fitting(&widths, width, size(more));
            let rtl = bar.direction() == gtk::TextDirection::Rtl;
            let place = |x: i32, wide: i32| gtk::Allocation::new(if rtl { width - x - wide } else { x }, 0, wide, height);
            let mut x = 0;
            for (index, (item, wide)) in items.iter().zip(&widths).enumerate() {
                item.set_child_visible(index < shown);
                if index < shown {
                    item.size_allocate(&place(x, *wide), -1);
                    x += wide + GAP;
                }
            }
            more.set_child_visible(shown < items.len());
            if shown < items.len() {
                more.size_allocate(&place(width - size(more), size(more)), -1);
            }
        }
    }

    pub fn children(bar: &gtk::Widget) -> Vec<gtk::Widget> {
        std::iter::successors(bar.first_child(), |child| child.next_sibling()).collect()
    }
}

glib::wrapper! {
    pub struct Fit(ObjectSubclass<imp::Fit>) @extends gtk::LayoutManager;
}

/// How many of these there is room for, with a button for the others unless there are none.
fn fitting(widths: &[i32], room: i32, more: i32) -> usize {
    let needed = |count: usize| widths[..count].iter().map(|width| width + GAP).sum::<i32>();
    if needed(widths.len()) - GAP <= room {
        return widths.len();
    }
    (0..widths.len()).rev().find(|count| needed(*count) + more <= room).unwrap_or(0)
}

/// What the bar has: a bookmark, or a folder with some.
#[derive(Clone)]
enum Item {
    Page(Page),
    Folder(String, Vec<Page>),
}

fn items() -> Vec<Item> {
    let pages = store::bookmarks();
    let folders = store::folders().into_iter().map(|name| {
        let inside = pages.iter().filter(|page| store::folder(&page.url).as_ref() == Some(&name)).cloned().collect();
        Item::Folder(name, inside)
    });
    pages.iter().filter(|page| store::folder(&page.url).is_none()).cloned().map(Item::Page).chain(folders).collect()
}

pub struct Bar {
    pub root: gtk::Box,
    more: gtk::MenuButton,
}

fn face(icon: &gtk::Image, name: &str) -> gtk::Box {
    let face = gtk::Box::builder().spacing(6).build();
    icon.set_halign(gtk::Align::Fill);
    face.append(icon);
    face.append(&gtk::Label::builder().label(name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(NAME_WIDTH).build());
    face
}

/// A button for a bookmark, in the bar or in a list. The latter closes.
fn page_button(page: &Page, list: Option<&gtk::Popover>) -> gtk::Button {
    let button = gtk::Button::builder().child(&face(&start_page::icon(&page.url, 16), &start_page::title(page))).tooltip_text(format!("{}\n{}", start_page::title(page), page.url)).css_classes(["flat"]).build();
    let close = { let list = list.map(|list| list.downgrade()); move || if let Some(list) = list.as_ref().and_then(|list| list.upgrade()) { list.popdown() } };
    let url = page.url.clone();
    button.connect_clicked({ let close = close.clone(); move |button| if let Some(window) = Window::of(button) {
        close();
        window.current().unwrap_or_else(|| window.add_tab(None, true)).load(&url);
    } });
    let url = page.url.clone();
    let middle = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
    middle.connect_released(move |click, _, _, _| if let Some(window) = click.widget().and_then(|widget| Window::of(&widget)) {
        window.add_tab(None, false).load(&url);
        close();
    });
    button.add_controller(middle);
    let (weak, page) = (button.downgrade(), page.clone());
    menu::context(&button, move || weak.upgrade().map(|button| start_page::bookmark_items(button.upcast_ref(), &page)).unwrap_or_default());
    button
}

/// The button of a folder, with a list of what is in it.
fn folder_button(name: &str, pages: Vec<Page>) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder().child(&face(&gtk::Image::from_icon_name("folder-symbolic"), name)).tooltip_text(name).css_classes(["flat"]).build();
    let items: Vec<_> = pages.into_iter().map(Item::Page).collect();
    button.set_create_popup_func(move |button| button.set_popover(Some(&list(&items))));
    button
}

fn list(items: &[Item]) -> gtk::Popover {
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).propagate_natural_width(true).max_content_height(480).child(&rows).build();
    let popover = gtk::Popover::builder().child(&scroll).css_classes(["bookmarks-list"]).build();
    for item in items {
        match item {
            Item::Page(page) => rows.append(&page_button(page, Some(&popover))),
            Item::Folder(name, pages) => {
                let inside = gtk::Box::new(gtk::Orientation::Vertical, 0);
                pages.iter().for_each(|page| inside.append(&page_button(page, Some(&popover))));
                rows.append(&gtk::Expander::builder().label_widget(&face(&gtk::Image::from_icon_name("folder-symbolic"), name)).child(&inside).build());
            }
        }
    }
    popover
}

impl Bar {
    pub fn new() -> Self {
        let root = gtk::Box::builder().css_classes(["bookmarks-bar"]).visible(false).build();
        root.set_layout_manager(Some(glib::Object::new::<Fit>()));
        let more = gtk::MenuButton::builder().icon_name("pan-down-symbolic").tooltip_text("More Bookmarks").css_classes(["flat"]).build();
        more.set_create_popup_func(glib::clone!(#[weak] root, move |more| {
            // Those in front of them are in the bar.
            let shown = imp::children(root.upcast_ref()).iter().filter(|child| child.is_child_visible() && *child != more.upcast_ref::<gtk::Widget>()).count();
            more.set_popover(Some(&list(&items().into_iter().skip(shown).collect::<Vec<_>>())));
        }));
        root.append(&more);
        Self { root, more }
    }

    pub fn show(&self, show: bool) {
        // The window may not be on the screen yet, which the other question is about as well.
        if self.root.get_visible() != show {
            self.root.set_visible(show);
            self.fill();
        }
    }

    pub fn fill(&self) {
        for child in imp::children(self.root.upcast_ref()).iter().filter(|child| *child != self.more.upcast_ref::<gtk::Widget>()) {
            self.root.remove(child);
        }
        if !self.root.get_visible() {
            return;
        }
        let items = items();
        if items.is_empty() {
            let hint = gtk::Label::builder().label("Bookmarked pages will appear here").ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label"]).build();
            hint.insert_before(&self.root, Some(&self.more));
        }
        for item in items {
            let button: gtk::Widget = match item {
                Item::Page(page) => page_button(&page, None).upcast(),
                Item::Folder(name, pages) => folder_button(&name, pages).upcast(),
            };
            button.insert_before(&self.root, Some(&self.more));
        }
    }

    pub fn has_open_list(&self) -> bool {
        imp::children(self.root.upcast_ref()).iter().any(|child| child.downcast_ref::<gtk::MenuButton>().is_some_and(|button| button.is_active()))
    }
}

/// Shows or hides the bar in all windows.
pub fn toggle() {
    store::set("bookmarks-bar", !store::flag("bookmarks-bar", false));
    app::windows().iter().for_each(Window::lay_out);
}

#[cfg(test)]
mod tests {
    use super::fitting;

    #[test]
    fn the_rest_is_behind_a_button() {
        let widths = [50, 50, 50];
        for (room, shown) in [(154, 3), (153, 2), (124, 2), (123, 1), (71, 0), (0, 0)] {
            assert_eq!(fitting(&widths, room, 20), shown, "in {room}");
        }
        assert_eq!(fitting(&[], 100, 20), 0);
    }
}
