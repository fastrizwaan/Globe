// SPDX-License-Identifier: GPL-3.0-or-later
//! Lets the tabs of a tab bar shrink down to their icons, so that many of them fit before the bar has to scroll.
//!
//! libadwaita has no setting for this. How far it shrinks tabs is the natural width that they report, which is fixed, but
//! a layout manager comes before a widget's own layout. Should a later version build its tab bar in another way, then the
//! tabs are not found, and keep their usual width.
use crate::{store::Style, tab_card::TabCard};
use adw::subclass::prelude::*;
use gtk::{glib, glib::translate::ToGlibPtr, prelude::*};

/// How narrow tabs get, without the space between them.
const MIN_WIDTH: i32 = 20;
/// Below this, there is only room for the icon. A tab lays itself out with negative widths if it gets much narrower.
const ICON_ONLY: i32 = 56;
/// Between the icon and the title in the layout of Chrome, besides their margins of 6.
const ICON_GAP: i32 = 3;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Layout;

    #[glib::object_subclass]
    impl ObjectSubclass for Layout {
        const NAME: &'static str = "GlobeTabLayout";
        type Type = super::Layout;
        type ParentType = gtk::LayoutManager;
    }
    impl ObjectImpl for Layout {}
    impl LayoutManagerImpl for Layout {
        fn measure(&self, tab: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (minimum, natural, minimum_baseline, natural_baseline) = own_measure(tab, orientation, for_size);
            let natural = if orientation == gtk::Orientation::Horizontal && !tab.has_css_class("pinned") { natural.min(MIN_WIDTH) } else { natural };
            (minimum.min(natural), natural, minimum_baseline, natural_baseline)
        }

        fn allocate(&self, tab: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            let chrome = tab.root().is_some_and(|window| window.has_css_class("strip"));
            // The curves of a tab are outside of its place.
            if let Some(place) = tab.parent() {
                // So are the round ends in Safari, where the tab itself keeps a long title inside.
                let safari = Style::of(tab) == Style::Safari;
                let clip = |on: bool| if on { gtk::Overflow::Hidden } else { gtk::Overflow::Visible };
                for (widget, overflow) in [(&place, clip(!chrome && !safari)), (tab, clip(safari))] {
                    if widget.overflow() != overflow {
                        widget.set_overflow(overflow);
                    }
                }
            }
            // Chrome shows the button for closing on every tab, and otherwise it is on the one with the pointer.
            if let Some(close) = children(tab).find(|child| child.has_css_class("tab-close-button")) {
                let shown = tab.state_flags().intersects(gtk::StateFlags::PRELIGHT | gtk::StateFlags::SELECTED);
                if chrome && close.opacity() < 1.0 {
                    close.set_opacity(1.0);
                } else if !chrome && !shown && close.opacity() == 1.0 {
                    close.set_opacity(0.0);
                }
            }
            if tab.has_css_class("pinned") {
                return own_allocate(tab, width, height, baseline);
            }
            let icon_only = width < ICON_ONLY;
            // As in Chrome, only the tab that is shown can be closed when there is no room for a button next to the icon.
            let closing = icon_only && tab.state_flags().contains(gtk::StateFlags::PRELIGHT | gtk::StateFlags::SELECTED);
            let (mut icon, mut indicator, mut close) = (None, None, None);
            for child in children(tab) {
                if child.has_css_class("tab-close-button") {
                    child.set_child_visible(!icon_only || closing);
                    close = Some(child);
                } else if child.has_css_class("tab-title") {
                    child.set_child_visible(!icon_only);
                } else if child.has_css_class("tab-indicator") {
                    indicator = Some(child);
                } else if child.is::<gtk::Image>() {
                    icon = Some(child);
                } else {
                    // The line below a tab that needs attention.
                    child.set_child_visible(!icon_only);
                }
            }
            if !icon_only {
                own_allocate(tab, width, height, baseline);
                if chrome {
                    from_start(tab, width, height, baseline);
                }
            }
            // As in a pinned tab, the sign for sound takes the place of the icon. It is no button where it fills the tab.
            let sound = indicator.filter(|indicator| indicator.is_visible());
            if let Some(sound) = &sound {
                if sound.can_target() == icon_only {
                    sound.set_can_target(!icon_only);
                }
                sound.set_child_visible(!closing);
            }
            if let Some(icon) = &icon {
                icon.set_child_visible(!icon_only || (sound.is_none() && !closing));
            }
            if closing && let Some(close) = close {
                let (w, h) = (close.measure(gtk::Orientation::Horizontal, -1).1, close.measure(gtk::Orientation::Vertical, -1).1);
                close.size_allocate(&gtk::Allocation::new((width - w) / 2, (height - h) / 2, w, h), -1);
            } else if icon_only && let Some(child) = sound.or(icon).filter(|child| child.is_visible()) {
                let wanted = child.measure(gtk::Orientation::Horizontal, height).1;
                // The margins of the icon are not the same on both sides.
                let uneven = (child.margin_end() - child.margin_start()) / 2;
                child.size_allocate(&gtk::Allocation::new((width - wanted) / 2 + uneven, 0, wanted, height), baseline);
            }
        }
    }

    /// Puts the icon and the title at the start of the tab, as Chrome does. In the middle, they move while the tab gets its width.
    fn from_start(tab: &gtk::Widget, width: i32, height: i32, baseline: i32) {
        let rtl = tab.direction() == gtk::TextDirection::Rtl;
        let wish = |child: &gtk::Widget| child.measure(gtk::Orientation::Horizontal, -1).1;
        let place = |child: &gtk::Widget, x: i32, wide: i32| {
            child.size_allocate(&gtk::Allocation::new(if rtl { width - x - wide } else { x }, 0, wide, height), baseline);
        };
        let style = Style::of(tab);
        let gap = match style { Style::Edge => ICON_GAP - 1, Style::Firefox => ICON_GAP - 4, _ => ICON_GAP };
        let (mut start, mut end, mut title) = (0, width, None);
        for child in children(tab).filter(|child| child.is_visible()) {
            if child.has_css_class("tab-title") {
                title = Some(child);
            } else if child.is::<gtk::Image>() {
                let wide = wish(&child);
                place(&child, start, wide);
                start += wide + gap;
            } else if child.has_css_class("tab-close-button") {
                end -= wish(&child);
            }
        }
        if let Some(sound) = children(tab).find(|child| child.has_css_class("tab-indicator") && child.is_visible()) {
            let wide = wish(&sound);
            end -= wide;
            place(&sound, end, wide);
        }
        if let Some(title) = title {
            // Its smallest width is with the end faded out.
            let wide = (end - start).min(wish(&title)).max(title.measure(gtk::Orientation::Horizontal, -1).0);
            // A bit lower than the middle, so that the letters and the icon seem to stand on the same line. Edge and Firefox do not.
            let low = i32::from(style == Style::Chrome);
            title.size_allocate(&gtk::Allocation::new(if rtl { width - start - wide } else { start }, low, wide, height), baseline);
        }
    }

    /// What the widget would do without a layout manager.
    fn own_measure(widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
        let (mut minimum, mut natural, mut minimum_baseline, mut natural_baseline) = (0, 0, -1, -1);
        if let Some(measure) = class(widget).measure {
            use glib::translate::IntoGlib;
            unsafe { measure(widget.to_glib_none().0, orientation.into_glib(), for_size, &mut minimum, &mut natural, &mut minimum_baseline, &mut natural_baseline) };
        }
        (minimum, natural, minimum_baseline, natural_baseline)
    }
    fn own_allocate(widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
        if let Some(allocate) = class(widget).size_allocate {
            unsafe { allocate(widget.to_glib_none().0, width, height, baseline) };
        }
    }
    fn class(widget: &gtk::Widget) -> &gtk::ffi::GtkWidgetClass {
        let instance: *mut gtk::ffi::GtkWidget = widget.to_glib_none().0;
        // Every instance starts with a pointer to its class, and that of a widget starts with this.
        unsafe { &*(*instance.cast::<glib::gobject_ffi::GTypeInstance>()).g_class.cast::<gtk::ffi::GtkWidgetClass>() }
    }
}

glib::wrapper! {
    pub struct Layout(ObjectSubclass<imp::Layout>) @extends gtk::LayoutManager;
}

fn children(widget: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> + use<> {
    std::iter::successors(widget.first_child(), |child| child.next_sibling())
}

/// The close button appears where the click was that selected the tab, so that a double click would close it.
fn guard(tab: &gtk::Widget) {
    let Some(close) = children(tab).find(|child| child.has_css_class("tab-close-button")) else { return };
    close.set_can_target(false);
    let time = tab.settings().gtk_double_click_time().max(0) as u64;
    glib::timeout_add_local_once(std::time::Duration::from_millis(time), glib::clone!(#[weak] close, move || close.set_can_target(true)));
}

fn close_button(tab: &gtk::Widget) -> Option<gtk::Button> {
    children(tab).find(|child| child.has_css_class("tab-close-button")).and_downcast()
}
fn dress(close: &gtk::Button, style: Style) {
    close.set_icon_name(&style.icon("close", "window-close-symbolic"));
}
/// Gives the tabs the signs of a style.
pub fn set_style(bar: &adw::TabBar, style: Style) {
    fn walk(widget: &gtk::Widget, style: Style) {
        for child in children(widget) {
            if child.css_name() != "tab" { walk(&child, style) } else if let Some(close) = close_button(&child) { dress(&close, style) }
        }
    }
    walk(bar.upcast_ref(), style);
}

pub fn allow(bar: &adw::TabBar) {
    // There is one box for the pinned tabs, and one for the others.
    fn find_boxes(widget: &gtk::Widget, bar: &adw::TabBar, card: &TabCard) {
        if widget.css_name() != "tabbox" {
            return children(widget).for_each(|child| find_boxes(&child, bar, card));
        }
        let (tabs, card, place) = (widget.observe_children(), card.clone(), widget.downgrade());
        tabs.connect_items_changed(move |_, _, _, added| {
            // GTK counts wrong once the first tab was moved, so what it says is at the position can be another tab.
            for child in place.upgrade().filter(|_| added > 0).iter().flat_map(children) {
                if child.css_name() == "tabboxchild" && let Some(tab) = child.first_child().filter(|tab| tab.layout_manager().is_none()) {
                    tab.set_layout_manager(Some(glib::Object::new::<Layout>()));
                    tab.connect_state_flags_changed(|tab, before| {
                        let changed = tab.state_flags() ^ before;
                        if changed.intersects(gtk::StateFlags::PRELIGHT | gtk::StateFlags::SELECTED) {
                            // In the place of the icon, the close button has a style of its own.
                            let closing = tab.width() < ICON_ONLY && tab.state_flags().contains(gtk::StateFlags::PRELIGHT | gtk::StateFlags::SELECTED);
                            if let Some(close) = children(tab).find(|child| child.has_css_class("tab-close-button")) {
                                if closing { close.add_css_class("instead-of-icon") } else { close.remove_css_class("instead-of-icon") }
                            }
                            tab.queue_allocate();
                        }
                        if changed.contains(gtk::StateFlags::SELECTED) && tab.state_flags().contains(gtk::StateFlags::SELECTED) && tab.width() < ICON_ONLY {
                            guard(tab);
                        }
                    });
                    // A long title goes on below the next tab, where it is not seen but would still take the pointer.
                    if let Some(title) = children(&tab).find(|child| child.has_css_class("tab-title")) {
                        title.set_can_target(false);
                    }
                    // The card would be behind it.
                    if let Some(close) = close_button(&tab) {
                        dress(&close, Style::of(&tab));
                        close.set_has_tooltip(false);
                        close.connect_opacity_notify(|close| if close.opacity() < 1.0 && close.root().is_some_and(|window| window.has_css_class("strip")) {
                            close.set_opacity(1.0);
                        });
                    }
                    card.watch(&tab);
                }
            }
        });
        // The list reports changes for as long as someone has it.
        bar.connect_destroy(move |_| { let _ = &tabs; });
    }
    find_boxes(bar.upcast_ref(), bar, &TabCard::new(bar));

    // A double click next to the tabs maximizes the window, but on them it is two clicks.
    let click = gtk::GestureClick::new();
    click.connect_pressed(|click, presses, x, y| {
        let Some(bar) = click.widget().filter(|_| presses > 1) else { return };
        let on = std::iter::successors(bar.pick(x, y, gtk::PickFlags::DEFAULT), |widget| widget.parent()).take_while(|widget| widget != &bar);
        if on.into_iter().any(|widget| widget.is::<gtk::Button>() || widget.css_name() == "tab") {
            click.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    bar.add_controller(click);
}
