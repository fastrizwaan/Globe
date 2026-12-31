// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures of pages: of a part that the user chooses, of what is seen, or of the whole page.
use crate::{engine::Event, ffi, tab::Tab};
use gtk::{cairo, gdk, glib, prelude::*};
use std::{cell::Cell, rc::Rc};

/// A smaller part than this was a click.
const LEAST: f64 = 4.0;
const WHOLE_PAGE: i32 = 10;
const VISIBLE_PAGE: i32 = 11;

/// The page is asked for what is seen of it, which it then keeps showing.
pub fn start(tab: &Tab) {
    if tab.view() != 0 {
        unsafe { ffi::gb_view_take_snapshot(tab.view()) };
    }
}

/// The part of a picture that lies under a part of the widget that shows it: the place and the size, in pixels.
fn part((x, y, width, height): (f64, f64, f64, f64), shown: (i32, i32), picture: (i32, i32)) -> (i32, i32, i32, i32) {
    let along = |start: f64, length: f64, shown: i32, picture: i32| {
        let scale = picture as f64 / shown.max(1) as f64;
        let edge = |at: f64| ((at * scale).round() as i32).clamp(0, picture);
        let (from, to) = (edge(start.min(start + length)), edge(start.max(start + length)));
        (from, to - from)
    };
    let ((x, width), (y, height)) = (along(x, width, shown.0, picture.0), along(y, height, shown.1, picture.1));
    (x, y, width, height)
}

/// Lets the user choose a part of the page.
pub fn choose(tab: &Tab, event: Event) {
    let view = event.view;
    let (width, height, stride) = (event.a as i32, event.b as i32, event.c as usize);
    let Some(mut data) = event.data.filter(|_| width > 0 && height > 0) else {
        return unsafe { ffi::gb_view_edit(view, VISIBLE_PAGE) };
    };
    // Pages are opaque, whatever their pixels say.
    data.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
    let data = glib::Bytes::from_owned(data);
    let texture = gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::B8g8r8a8Premultiplied, &data, stride);

    let picture = gtk::Picture::builder().paintable(&texture).content_fit(gtk::ContentFit::Fill).can_shrink(true).build();
    let chosen: Rc<Cell<Option<(f64, f64, f64, f64)>>> = Default::default();
    let shade = gtk::DrawingArea::new();
    shade.set_cursor_from_name(Some("crosshair"));
    shade.set_draw_func({ let chosen = chosen.clone(); move |_, context, width, height| {
        context.set_source_rgba(0.0, 0.0, 0.0, 0.4);
        context.rectangle(0.0, 0.0, width as f64, height as f64);
        if let Some((x, y, w, h)) = chosen.get() {
            context.rectangle(x, y, w, h);
        }
        context.set_fill_rule(cairo::FillRule::EvenOdd);
        let _ = context.fill();
        if let Some((x, y, w, h)) = chosen.get() {
            context.set_source_rgb(1.0, 1.0, 1.0);
            context.set_line_width(1.0);
            context.rectangle(x + 0.5, y + 0.5, w - 1.0, h - 1.0);
            let _ = context.stroke();
        }
    } });
    let bar = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).valign(gtk::Align::Start).margin_top(12).css_classes(["osd", "toolbar", "screenshot-bar"]).build();
    bar.append(&gtk::Label::builder().label("Drag Over a Part").ellipsize(gtk::pango::EllipsizeMode::End).margin_start(6).margin_end(6).build());
    let all = gtk::Overlay::builder().child(&picture).focusable(true).css_classes(["screenshot"]).build();
    all.add_overlay(&shade);
    all.add_overlay(&bar);

    let weak = Rc::downgrade(&tab.0);
    let leave = glib::clone!(#[weak] all, move || {
        if all.parent().is_none() {
            return;
        }
        // The button that was clicked is still in use.
        let weak = weak.clone();
        glib::idle_add_local_once(move || if let Some(tab) = weak.upgrade().map(Tab) {
            if all.parent().is_some() {
                tab.root.remove_overlay(&all);
            }
            if tab.root.is_mapped() {
                tab.focus();
            }
        });
    });
    let (visible, whole) = (gtk::Button::builder().label("Visible Page").build(), gtk::Button::builder().label("Whole Page").build());
    // This is it already.
    visible.connect_clicked({ let (leave, data) = (leave.clone(), data.clone()); move |_| {
        unsafe { ffi::gb_view_save_picture(view, data[..].as_ptr(), width, height, stride) };
        leave();
    } });
    whole.connect_clicked({ let leave = leave.clone(); move |_| {
        unsafe { ffi::gb_view_edit(view, WHOLE_PAGE) };
        leave();
    } });
    bar.append(&visible);
    bar.append(&whole);
    let cancel = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Cancel").build();
    cancel.connect_clicked({ let leave = leave.clone(); move |_| leave() });
    bar.append(&cancel);

    let drag = gtk::GestureDrag::new();
    let area = move |drag: &gtk::GestureDrag, (x, y): (f64, f64)| {
        let widget = drag.widget()?;
        let (from_x, from_y) = drag.start_point()?;
        let (to_x, to_y) = ((from_x + x).clamp(0.0, widget.width() as f64), (from_y + y).clamp(0.0, widget.height() as f64));
        Some((from_x.min(to_x), from_y.min(to_y), (to_x - from_x).abs(), (to_y - from_y).abs()))
    };
    drag.connect_drag_update(glib::clone!(#[weak] shade, #[weak] bar, #[strong] chosen, move |drag, x, y| {
        // It could be over what is wanted.
        bar.set_visible(false);
        chosen.set(area(drag, (x, y)));
        shade.queue_draw();
    }));
    drag.connect_drag_end(glib::clone!(#[weak] shade, #[weak] bar, #[strong] chosen, #[strong] leave, move |_, _, _| {
        let Some(area) = chosen.take().filter(|area| area.2 >= LEAST && area.3 >= LEAST) else {
            bar.set_visible(true);
            shade.queue_draw();
            return;
        };
        let (x, y, w, h) = part(area, (shade.width(), shade.height()), (width, height));
        if w > 0 && h > 0 {
            let from = &data[y as usize * stride + x as usize * 4..];
            unsafe { ffi::gb_view_save_picture(view, from.as_ptr(), w, h, stride) };
        }
        leave();
    }));
    shade.add_controller(drag);
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed({ let leave = leave.clone(); move |_, key, _, _| if key == gdk::Key::Escape {
        leave();
        glib::Propagation::Stop
    } else {
        glib::Propagation::Proceed
    } });
    all.add_controller(keys);
    // The user went to another tab.
    all.connect_unmap(move |_| leave());

    // Asked for once more, it starts again.
    if let Some(before) = std::iter::successors(tab.root.first_child(), |child| child.next_sibling()).find(|child| child.has_css_class("screenshot")) {
        tab.root.remove_overlay(&before);
    }
    tab.root.add_overlay(&all);
    all.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::part;

    #[test]
    fn parts_are_in_pixels() {
        assert_eq!(part((10.0, 20.0, 30.0, 40.0), (100, 100), (100, 100)), (10, 20, 30, 40));
        assert_eq!(part((10.0, 20.0, 30.0, 40.0), (100, 100), (200, 125)), (20, 25, 60, 50));
        // It never reaches beyond the picture.
        assert_eq!(part((90.0, 0.0, 30.0, 200.0), (100, 100), (100, 100)), (90, 0, 10, 100));
    }
}
