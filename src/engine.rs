// SPDX-License-Identifier: GPL-3.0-or-later
//! A safe layer over the bridge. Everything runs on the main thread.
//!
//! The bridge reports events while it is being called, so they are queued here and handled from the main loop, where
//! no caller holds on to anything.
use crate::ffi::{self, GbEvent, GbFrame};
use gtk::{gdk, glib, prelude::*};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::{CStr, CString, c_char},
    path::Path,
    ptr,
};

macro_rules! kinds {
    ($($name:ident)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(i32)]
        pub enum Kind { Unknown = 0, $($name),* }
        impl Kind {
            fn from_raw(raw: i32) -> Self {
                const ALL: &[Kind] = &[Kind::Unknown, $(Kind::$name),*];
                ALL.get(raw as usize).copied().unwrap_or(Kind::Unknown)
            }
        }
    };
}
// The order is that of GbEventKind.
kinds! {
    State Favicon LoadFinish Visit VisitTitle LinkHover Cursor Tooltip Close Activate NewTab KeyUnhandled FindResult
    Alert Confirm Prompt DismissDialog BeforeUnload ExternalUrl Permission CancelPermission PasteConfirm Auth CancelAuth
    FilePicker ColorPicker DatePicker WithdrawPicker Select CloseSelect ContextMenu Fullscreen Download DownloadRemoved DownloadPath
    SetClipboard ReadClipboard SetClipboardItem Notification NotificationClose Error InputMethod Validation
    SearchSuggestions Quit Settings Disconnected FrameRetired Discard
    ExtensionIcon Extensions ExtensionShortcuts PopupOpen PopupResize PopupShow PopupClose ExtensionPrompt ExtensionPromptClose
    ExtensionNotice ChooseExtension WindowRequest NothingToScroll
    MediaArt Media Awake DropUnused Highlight
    PictureOpen PictureHide PictureSize PictureClose PictureControl PicturePress PointerLock Spelling
    SidebarOpen SidebarShow SidebarClose Places PasskeyChoice SecurityKey PhonePrompt Pin PasskeyDismiss PasskeyMessage Screenshot Snapshot Saved
}

pub const LOADING: i64 = 1;
pub const CAN_GO_BACK: i64 = 2;
pub const CAN_GO_FORWARD: i64 = 4;
pub const CRASHED: i64 = 8;
pub const PLAYS_AUDIO: i64 = 16;
pub const MUTED: i64 = 32;

pub const MENU_EDITABLE: i64 = 1;
pub const MENU_IMAGE_COPY: i64 = 2;
pub const MENU_INSPECT: i64 = 4;
pub const MENU_IMAGE: i64 = 8;
pub const MENU_MEDIA: i64 = 16;
pub const MENU_LINK: i64 = 32;
pub const MENU_CAN_UNDO: i64 = 64;
pub const MENU_CAN_REDO: i64 = 128;
pub const MENU_EXTENSIONS: i64 = 256;
pub const MENU_VIDEO: i64 = 512;
pub const MENU_PLAYS: i64 = 1024;
pub const MENU_MUTED: i64 = 2048;
pub const MENU_CONTROLS: i64 = 4096;
pub const MENU_LOOPS: i64 = 8192;
pub const MENU_FILLS_SCREEN: i64 = 16384;
pub const MENU_SPEED: i64 = 32768;
pub const MENU_HIGHLIGHT: i64 = 65536;
pub const MENU_IS_PICTURE: i64 = 131072;
pub const MENU_CAN_BE_PICTURE: i64 = 262144;

#[derive(Debug)]
pub struct Event {
    pub kind: Kind,
    pub view: u64,
    pub id: u64,
    pub a: i64,
    pub b: i64,
    pub c: i64,
    pub d: i64,
    pub x: f64,
    pub s1: Option<String>,
    pub s2: Option<String>,
    pub s3: Option<String>,
    pub data: Option<Vec<u8>>,
}

impl Event {
    pub fn text(&self) -> &str {
        self.s1.as_deref().unwrap_or("")
    }
}

/// A frame of a page. The texture can be larger than the painted part.
#[derive(Clone)]
pub struct Frame {
    pub texture: gdk::Texture,
    pub width: i32,
    pub height: i32,
}

type EventHandler = Box<dyn Fn(Event)>;
type FrameHandler = Box<dyn Fn(Frame)>;

thread_local! {
    static QUEUE: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static SETTINGS: RefCell<Value> = const { RefCell::new(Value::Null) };
    static LAST_CHANGE: Cell<u64> = const { Cell::new(0) };
    static SCHEDULED: Cell<bool> = const { Cell::new(false) };
    static HANDLER: RefCell<Option<EventHandler>> = const { RefCell::new(None) };
    static FRAMES: RefCell<HashMap<u64, FrameHandler>> = RefCell::new(HashMap::new());
}

unsafe fn owned(text: *const c_char) -> Option<String> {
    (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
}

extern "C" fn on_event(raw: *const GbEvent) {
    let raw = unsafe { &*raw };
    let kind = Kind::from_raw(raw.kind);
    let size = match kind {
        Kind::Favicon | Kind::ExtensionIcon | Kind::MediaArt | Kind::Snapshot => (raw.b * raw.c).max(0) as usize,
        Kind::SecurityKey => raw.b.max(0) as usize,
        Kind::SetClipboardItem => raw.a.max(0) as usize,
        _ => 0,
    };
    let event = unsafe {
        Event {
            kind, view: raw.view, id: raw.id, a: raw.a, b: raw.b, c: raw.c, d: raw.d, x: raw.x,
            s1: owned(raw.s1), s2: owned(raw.s2), s3: owned(raw.s3),
            data: (!raw.data.is_null()).then(|| std::slice::from_raw_parts(raw.data, size).to_vec()),
        }
    };
    QUEUE.with_borrow_mut(|queue| queue.push_back(event));
    if !SCHEDULED.replace(true) {
        glib::idle_add_local_full(glib::Priority::DEFAULT, || {
            SCHEDULED.set(false);
            while let Some(event) = QUEUE.with_borrow_mut(VecDeque::pop_front) {
                HANDLER.with_borrow(|handler| if let Some(handler) = handler { handler(event) });
            }
            glib::ControlFlow::Break
        });
    }
}

/// Tells the engine that a frame is no longer read. The last reference to a texture can go away on any thread.
struct Lease(u64);
impl Drop for Lease {
    fn drop(&mut self) {
        let token = self.0;
        glib::MainContext::default().invoke(move || unsafe { ffi::gb_frame_release(token) });
    }
}

/// The pixels of a frame in memory shared with the engine, which stay valid until the lease ends.
struct SharedPixels {
    data: *const u8,
    size: usize,
    _lease: Lease,
}
unsafe impl Send for SharedPixels {}
impl AsRef<[u8]> for SharedPixels {
    fn as_ref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.data, self.size) }
    }
}

extern "C" fn on_frame(raw: *const GbFrame) {
    let raw = unsafe { &*raw };
    let lease = Lease(raw.token);
    let texture = if raw.pixels.is_null() {
        dmabuf_texture(raw, lease)
    } else {
        let size = raw.stride as usize * raw.height as usize;
        let bytes = glib::Bytes::from_owned(SharedPixels { data: raw.pixels, size, _lease: lease });
        Some(gdk::MemoryTexture::new(raw.width, raw.height, gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, raw.stride as usize).upcast())
    };
    let Some(texture) = texture else { return };
    FRAMES.with_borrow(|views| {
        if let Some(show) = views.get(&raw.view) {
            show(Frame { texture, width: raw.width, height: raw.height });
        }
    });
}

/// The engine calls the format of its frames ARGB, but pages are opaque. GTK can only pass opaque ones to the compositor of
/// the desktop when something of the window, such as a shadow, is above them.
const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");

fn dmabuf_texture(raw: &GbFrame, lease: Lease) -> Option<gdk::Texture> {
    let fds = raw.fds;
    let planes = raw.n_planes as usize;
    let done = move || {
        for fd in &fds[..planes] {
            drop(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(*fd) });
        }
        drop(lease);
    };
    let mut builder = gdk::DmabufTextureBuilder::new()
        .set_display(&gdk::Display::default()?)
        .set_width(raw.buffer_width as u32)
        .set_height(raw.buffer_height as u32)
        .set_fourcc(if raw.fourcc == ARGB8888 { XRGB8888 } else { raw.fourcc })
        .set_modifier(raw.modifier)
        .set_n_planes(raw.n_planes)
        .set_premultiplied(true);
    for plane in 0..raw.n_planes {
        let i = plane as usize;
        builder = unsafe { builder.set_fd(plane, raw.fds[i]) }.set_offset(plane, raw.offsets[i]).set_stride(plane, raw.strides[i]);
    }
    match unsafe { builder.build_with_release_func(done) } {
        Ok(texture) => Some(texture),
        Err(error) => {
            eprintln!("Globe: GTK cannot show frames from GPU memory ({error}), so they are copied instead");
            set_uses_dmabuf(false);
            None
        }
    }
}

pub fn c(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap()
}

pub fn take(text: *mut c_char) -> Option<String> {
    let result = unsafe { owned(text) };
    if !text.is_null() {
        unsafe { ffi::gb_string_free(text) };
    }
    result
}

pub fn set_uses_dmabuf(uses: bool) {
    unsafe { ffi::gb_set_accept_dmabuf(uses) };
}

/// Finds what kinds of GPU memory GTK can show, before the engine starts.
pub fn negotiate_dmabuf(display: &gdk::Display) {
    if std::env::var_os("GLOBE_NO_DMABUF").is_some() {
        return;
    }
    let formats = display.dmabuf_formats();
    let modifiers: Vec<u64> = (0..formats.n_formats()).map(|i| formats.format(i)).filter(|f| f.0 == XRGB8888).map(|f| f.1).collect();
    if modifiers.is_empty() {
        return;
    }
    unsafe { ffi::gb_set_dmabuf_modifiers(modifiers.as_ptr(), modifiers.len()) };
    set_uses_dmabuf(true);
}

pub fn start(root: &Path, profile: &Path, dark: bool, handler: impl Fn(Event) + 'static) -> i32 {
    HANDLER.set(Some(Box::new(handler)));
    unsafe { ffi::gb_init(c(&root.to_string_lossy()).as_ptr(), c(&profile.to_string_lossy()).as_ptr(), dark, on_event, on_frame) }
}

pub fn shutdown() {
    FRAMES.with_borrow_mut(HashMap::clear);
    unsafe { ffi::gb_shutdown() };
}

pub fn show_frames(view: u64, show: impl Fn(Frame) + 'static) {
    FRAMES.with_borrow_mut(|views| views.insert(view, Box::new(show)));
}

pub fn destroy_view(view: u64) {
    FRAMES.with_borrow_mut(|views| views.remove(&view));
    unsafe { ffi::gb_view_destroy(view) };
}

/// What the engine and the bridge keep of a page that was unloaded: its history, the state of its site, and its scrolling.
pub struct Discarded(u64);
impl Discarded {
    /// The view still has to be destroyed. There is nothing if the page has to stay.
    pub fn from_view(view: u64) -> Option<Self> {
        Some(unsafe { ffi::gb_view_discard(view) }).filter(|id| *id != 0).map(Self)
    }
    pub fn restore(self, view: u64) -> bool {
        unsafe { ffi::gb_view_restore(view, self.0) }
    }
}
impl Drop for Discarded {
    fn drop(&mut self) {
        unsafe { ffi::gb_forget_discarded(self.0) };
    }
}

pub fn load(view: u64, url: &str) {
    unsafe { ffi::gb_view_load(view, c(url).as_ptr()) };
}

/// The URL that the text stands for, or nothing if it reads as a search.
pub fn url_from_input(text: &str) -> Option<String> {
    take(unsafe { ffi::gb_url_from_input(c(text).as_ptr()) })
}

pub fn url_for_display(url: &str) -> String {
    take(unsafe { ffi::gb_url_for_display(c(url).as_ptr()) }).unwrap_or_else(|| url.to_owned())
}

/// Asks a search engine for suggestions. The answer is an event with the same id.
pub fn fetch_suggestions(id: u64, engine: &str, query: &str) {
    unsafe { ffi::gb_fetch_suggestions(id, c(engine).as_ptr(), c(query).as_ptr(), false) };
}

/// Sends the traffic of pages through a proxy. This only has an effect before the engine starts.
pub fn set_proxy(address: &str) {
    unsafe { ffi::gb_set_proxy(c(address).as_ptr()) };
}

pub fn registrable_domain(url: &str) -> Option<String> {
    take(unsafe { ffi::gb_registrable_domain(c(url).as_ptr()) })
}

/// The engine's settings, with the changes that were sent to it.
pub fn settings() -> Value {
    SETTINGS.with_borrow(Clone::clone)
}

pub fn read_settings() {
    let text = take(unsafe { ffi::gb_settings_json() }).unwrap_or_default();
    SETTINGS.set(serde_json::from_str(&text).unwrap_or_default());
}

/// Takes what the engine reports, unless it is from before a change that was made here. Returns whether it was taken.
pub fn settings_reported(text: &str, last_change: u64) -> bool {
    if last_change < LAST_CHANGE.get() {
        return false;
    }
    serde_json::from_str(text).map(|settings| SETTINGS.set(settings)).is_ok()
}

pub fn update_settings(changes: &Value) {
    fn merge(into: &mut Value, changes: &Value) {
        match changes.as_object() {
            Some(changes) => {
                if !into.is_object() {
                    *into = serde_json::json!({});
                }
                changes.iter().for_each(|(key, value)| merge(&mut into[key], value));
            }
            None => *into = changes.clone(),
        }
    }
    SETTINGS.with_borrow_mut(|settings| merge(settings, changes));
    LAST_CHANGE.set(unsafe { ffi::gb_update_settings(c(&changes.to_string()).as_ptr()) });
}

pub fn find(view: u64, text: &str, match_case: bool) {
    unsafe { ffi::gb_view_find(view, c(text).as_ptr(), match_case) };
}

/// Also for a date or a time.
pub fn answer_prompt(id: u64, text: Option<&str>) {
    let text = text.map(c);
    unsafe { ffi::gb_answer_prompt(id, text.as_ref().map_or(ptr::null(), |t| t.as_ptr())) };
}

pub fn answer_auth(id: u64, credentials: Option<(&str, &str)>) {
    let user = credentials.map(|(user, _)| c(user));
    let password = c(credentials.map_or("", |(_, password)| password));
    unsafe { ffi::gb_answer_auth(id, user.as_ref().map_or(ptr::null(), |t| t.as_ptr()), password.as_ptr()) };
}

pub fn answer_pin(id: u64, pin: Option<&str>) {
    let pin = pin.map(c);
    unsafe { ffi::gb_answer_pin(id, pin.as_ref().map_or(ptr::null(), |pin| pin.as_ptr())) };
}

pub fn answer_files(id: u64, paths: &[String]) {
    let owned: Vec<_> = paths.iter().map(|path| c(path)).collect();
    let raw: Vec<_> = owned.iter().map(|path| path.as_ptr()).collect();
    unsafe { ffi::gb_answer_files(id, raw.as_ptr(), raw.len()) };
}

pub fn answer_download_path(id: u64, path: Option<&Path>) {
    let path = path.map(|path| c(&path.to_string_lossy()));
    unsafe { ffi::gb_answer_download_path(id, path.as_ref().map_or(ptr::null(), |t| t.as_ptr())) };
}

pub fn answer_clipboard_text(id: u64, text: &str) {
    unsafe { ffi::gb_answer_clipboard_text(id, c(text).as_ptr()) };
}

pub fn answer_clipboard_item(id: u64, parts: &[(String, Vec<u8>)]) {
    let names: Vec<_> = parts.iter().map(|(name, _)| c(name)).collect();
    let names: Vec<_> = names.iter().map(|name| name.as_ptr()).collect();
    let data: Vec<_> = parts.iter().map(|(_, data)| data.as_ptr()).collect();
    let sizes: Vec<_> = parts.iter().map(|(_, data)| data.len()).collect();
    unsafe { ffi::gb_answer_clipboard_item(id, names.as_ptr(), data.as_ptr(), sizes.as_ptr(), parts.len()) };
}
