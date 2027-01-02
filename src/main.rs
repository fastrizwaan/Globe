// SPDX-License-Identifier: GPL-3.0-or-later
//! Globe: a GNOME web browser on the Ladybird engine.
mod address_panels;
mod app;
mod bookmarks_bar;
mod closed;
mod dialogs;
mod downloads;
mod engine;
mod extensions;
mod ffi;
mod glide;
mod keyboard;
mod library;
mod location;
mod media_controls;
mod menu;
mod page_view;
mod passkeys;
mod picture;
mod places;
mod preferences;
mod relay;
mod screenshot;
mod shortcut_editor;
mod shortcuts;
mod side_panel;
mod side_tabs;
mod site_panel;
mod start_page;
mod store;
mod tab;
mod tab_card;
mod tab_drag;
mod tab_list;
mod tab_strip;
mod theme;
mod tiny_tabs;
mod window;
mod xpi;

pub const APP_ID: &str = "io.github.fastrizwaan.Globe";

fn main() -> gtk::glib::ExitCode {
    // GTK's renderer for Vulkan, which it prefers, takes over 30 MB more here and is no faster. GTK would still load the
    // drivers for Vulkan, which take another 15 MB.
    if std::env::var_os("GSK_RENDERER").is_none() && std::env::var_os("GDK_DISABLE").is_none() {
        // SAFETY: no other thread runs yet.
        unsafe {
            std::env::set_var("GSK_RENDERER", "gl");
            std::env::set_var("GDK_DISABLE", "vulkan");
        }
    }
    app::run()
}
