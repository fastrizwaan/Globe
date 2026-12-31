// SPDX-License-Identifier: GPL-3.0-or-later
//! The declarations of bridge/bridge.h.
use std::ffi::{c_char, c_double, c_int};

#[repr(C)]
pub struct GbEvent {
    pub kind: i32,
    pub view: u64,
    pub id: u64,
    pub a: i64,
    pub b: i64,
    pub c: i64,
    pub d: i64,
    pub x: c_double,
    pub s1: *const c_char,
    pub s2: *const c_char,
    pub s3: *const c_char,
    pub data: *const u8,
}

#[repr(C)]
pub struct GbFrame {
    pub view: u64,
    pub token: u64,
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub pixels: *const u8,
    pub fourcc: u32,
    pub n_planes: u32,
    pub modifier: u64,
    pub buffer_width: i32,
    pub buffer_height: i32,
    pub fds: [i32; 4],
    pub offsets: [u32; 4],
    pub strides: [u32; 4],
}

type S = *const c_char;

/// A window as extensions see it.
#[repr(C)]
pub struct GbWindow {
    pub key: u64,
    pub is_private: bool,
    pub is_popup: bool,
    pub focused: bool,
    pub closing: bool,
    pub state: i32,
    pub width: i32,
    pub height: i32,
    pub views: *const u64,
    pub n_views: usize,
    pub current: i64,
}

unsafe extern "C" {
    /// Of glibc.
    pub fn malloc_trim(keep: usize) -> c_int;
}

unsafe extern "C" {
    pub fn gb_init(root: S, profile: S, dark: bool, event: extern "C" fn(*const GbEvent), frame: extern "C" fn(*const GbFrame)) -> c_int;
    pub fn gb_shutdown();
    pub fn gb_ui_started();
    pub fn gb_report_window(window: *const GbWindow);
    pub fn gb_window_request_done(request: u64, error: S, window: u64);
    pub fn gb_set_shortcuts(shortcuts: S);
    pub fn gb_install_extension(path: S);
    pub fn gb_extension_pin(extension: S, pinned: bool);
    pub fn gb_extension_options(view: u64, extension: S);
    pub fn gb_extension_click(view: u64, extension: S, sidebar: bool);
    pub fn gb_sidebar_opened(view: u64);
    pub fn gb_history_visited(url: S, title: S, visits: i64, time: i64);
    pub fn gb_history_removed(all: bool, urls: *const S, count: usize);
    pub fn gb_closed_tabs_changed();
    pub fn gb_extension_shortcut(view: u64, shortcut: S);
    pub fn gb_extension_menu(view: u64) -> *mut c_char;
    pub fn gb_extension_button_menu(view: u64, extension: S) -> *mut c_char;
    pub fn gb_extension_menu_click(view: u64, item: u64);
    pub fn gb_view_set_pinned(view: u64, pinned: bool);
    pub fn gb_popup_adopt(view: u64, private: bool, scale: f64);
    pub fn gb_popup_shown(view: u64);
    pub fn gb_popup_dismissed(view: u64);
    pub fn gb_set_mobile(mobile: bool);
    pub fn gb_set_proxy(address: S);
    pub fn gb_set_screen(width: i32, height: i32);
    pub fn gb_set_theme(interface_dark: bool, websites_dark: bool, accent: u32);
    pub fn gb_set_accept_dmabuf(accept: bool);
    pub fn gb_set_dmabuf_modifiers(modifiers: *const u64, count: usize);
    pub fn gb_update_settings(json: S) -> u64;
    pub fn gb_settings_json() -> *mut c_char;
    pub fn gb_string_free(text: *mut c_char);
    pub fn gb_url_from_input(text: S) -> *mut c_char;
    pub fn gb_url_for_display(url: S) -> *mut c_char;
    pub fn gb_fetch_suggestions(id: u64, engine: S, query: S, private: bool);
    pub fn gb_registrable_domain(url: S) -> *mut c_char;

    pub fn gb_view_new(private: bool, scale: f64, page_host: u64) -> u64;
    pub fn gb_view_destroy(view: u64);
    pub fn gb_view_discard(view: u64) -> u64;
    pub fn gb_view_keep(view: u64);
    pub fn gb_view_restore(view: u64, discarded: u64) -> bool;
    pub fn gb_forget_discarded(discarded: u64);
    pub fn gb_reset_private_session();
    pub fn gb_view_refresh(view: u64);
    pub fn gb_view_load(view: u64, url: S);
    pub fn gb_view_reload(view: u64, bypass_cache: bool);
    pub fn gb_view_stop(view: u64);
    pub fn gb_view_go(view: u64, delta: i32);
    pub fn gb_view_set_viewport(view: u64, width: i32, height: i32, scale: f64);
    pub fn gb_view_set_frame_rate(view: u64, window: u64, frames_per_second: f64);
    pub fn gb_set_paint_time(window: u64, time: i64, interval: i64);
    pub fn gb_view_set_visible(view: u64, visible: bool);
    pub fn gb_view_set_awake(view: u64, awake: bool);
    pub fn gb_view_set_focus(view: u64, focused: bool);
    pub fn gb_view_set_fullscreen(view: u64, on: bool);
    pub fn gb_view_exit_fullscreen(view: u64);
    pub fn gb_view_zoom(view: u64, direction: i32);
    pub fn gb_view_toggle_mute(view: u64);
    pub fn gb_view_request_close(view: u64);
    pub fn gb_active_view_changed(view: u64);
    pub fn gb_view_edit(view: u64, edit: c_int);
    pub fn gb_view_take_snapshot(view: u64);
    pub fn gb_view_save_picture(view: u64, pixels: *const u8, width: i32, height: i32, stride: usize);
    pub fn gb_view_follow_menu_link(view: u64, how: c_int);
    pub fn gb_view_follow_menu_media(view: u64, how: c_int);
    pub fn gb_view_menu_media(view: u64, what: c_int);
    pub fn gb_view_menu_media_speed(view: u64, speed: f64);
    pub fn gb_view_drag(view: u64, kind: i32, x: f64, y: f64, modifiers: u32, paths: S) -> u64;
    pub fn gb_picture_adopt(view: u64, private: bool, scale: f64);
    pub fn gb_picture_refuse(view: u64);
    pub fn gb_picture_resized(view: u64, width: i32, height: i32);
    pub fn gb_picture_closed(view: u64, goes_on: bool);
    pub fn gb_view_mouse_by(view: u64, x: f64, y: f64, dx: f64, dy: f64, buttons: u32, modifiers: u32);
    pub fn gb_view_has_pointer(view: u64);
    pub fn gb_view_exit_pointer_lock(view: u64);
    pub fn gb_pointer_hold(surface: *mut std::ffi::c_void, device: *mut std::ffi::c_void, held: extern "C" fn(), moved: extern "C" fn(f64, f64), freed: extern "C" fn()) -> bool;
    pub fn gb_pointer_let_go();
    pub fn gb_view_correct(view: u64, what: i32, text: S);
    pub fn gb_set_spelling(on: bool);
    pub fn gb_media_action(action: i32, value: f64);
    pub fn gb_view_find(view: u64, text: S, match_case: bool);
    pub fn gb_view_find_step(view: u64, direction: i32);
    pub fn gb_view_find_end(view: u64);

    pub fn gb_view_mouse(view: u64, kind: i32, x: f64, y: f64, button: u32, buttons: u32, modifiers: u32, clicks: i32);
    pub fn gb_view_scroll(view: u64, x: f64, y: f64, dx: f64, dy: f64, precise: bool, phase: i32, modifiers: u32);
    pub fn gb_view_pinch(view: u64, x: f64, y: f64, scale_delta: f64, continues: bool);
    pub fn gb_view_key(view: u64, input: u64, down: bool, keyval: u32, keycode: u32, unmodified: u32, modifiers: u32, repeat: bool);
    pub fn gb_view_ime_commit(view: u64, text: S);
    pub fn gb_view_ime_preedit(view: u64, text: S);

    pub fn gb_answer_alert(id: u64);
    pub fn gb_answer_prompt(id: u64, text: S);
    pub fn gb_answer_yes_no(id: u64, yes: bool);
    pub fn gb_answer_permission(id: u64, outcome: i32);
    pub fn gb_answer_auth(id: u64, user: S, password: S);
    pub fn gb_answer_files(id: u64, paths: *const S, count: usize);
    pub fn gb_answer_color(view: u64, id: u64, picked: bool, argb: u32);
    pub fn gb_answer_select(view: u64, id: u64, item: i64);
    pub fn gb_answer_download_path(id: u64, path: S);
    pub fn gb_answer_passkey_choice(id: u64, index: i64);
    pub fn gb_answer_pin(id: u64, pin: S);
    pub fn gb_answer_places(id: u64, what: i32, text: S, number: u64);
    pub fn gb_answer_clipboard_text(id: u64, text: S);
    pub fn gb_answer_clipboard_item(id: u64, types: *const S, data: *const *const u8, sizes: *const usize, count: usize);
    pub fn gb_notification_result(id: u64, what: i32);
    pub fn gb_download_control(id: u64, what: i32);
    pub fn gb_frame_release(token: u64);
}
