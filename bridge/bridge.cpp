// Globe's side of the connection to the Ladybird Hub, behind the C interface in bridge.h.
// SPDX-License-Identifier: GPL-3.0-or-later
#include "bridge.h"
#include "event_loop.h"
#include "spelling.h"
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <HubClientDefaults.h>
#include <Hub/HubServerEndpoint.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Process.h>
#include <LibCore/System.h>
#include <LibGfx/SystemTheme.h>
#include <LibIPC/ConnectionToServer.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/Transport.h>
#include <LibURL/Parser.h>
#include <LibWebCommon/CSS/SystemColor.h>
#include <LibWebCommon/UIEvents/PhysicalKey.h>
#include <LibGamepad/SDLGamepadSource.h>
#include <LibIPC/Limits.h>
#include <LibWebView/GeolocationProviderPortal.h>
#include <LibWebView/PageBackingStores.h>
#include <LibWebView/URL.h>
#include <LibWebView/Utilities.h>
#include <AK/Hex.h>
#include <fcntl.h>
#include <gdk/gdk.h>
#include <gio/gio.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

namespace {

GbEventCallback s_on_event;
GbFrameCallback s_on_frame;
ByteString s_engine_root;
bool s_dark;
bool s_websites_dark;
Gfx::Color s_accent { 0x35, 0x84, 0xe4 };
bool s_accept_dmabuf;
Gfx::IntSize s_screen { 1920, 1080 };
Vector<u64>& dmabuf_modifiers()
{
    static auto* modifiers = new Vector<u64>;
    return *modifiers;
}

ByteString str(char const* text) { return ByteString(text ? text : ""); }
Utf16String utf16(char const* text) { return Utf16String::from_utf8_with_replacement_character(StringView { text ? text : "", text ? strlen(text) : 0 }); }
String utf8(char const* text) { return String::from_utf8_with_replacement_character(StringView { text ? text : "", text ? strlen(text) : 0 }); }
ByteString narrow(Utf16String const& text) { return text.to_byte_string(); }
Optional<URL::URL> parse(char const* text) { return URL::Parser::basic_parse(utf8(text)); }

// Builds an event, and keeps its strings alive while it is delivered.
struct Event {
    explicit Event(GbEventKind kind, u64 view = 0)
    {
        event.kind = kind;
        event.view = view;
    }
    Event& id(u64 value) { return event.id = value, *this; }
    Event& nums(i64 a, i64 b = 0, i64 c = 0, i64 d = 0) { return event.a = a, event.b = b, event.c = c, event.d = d, *this; }
    Event& x(double value) { return event.x = value, *this; }
    Event& s1(ByteString value) { return text[0] = move(value), event.s1 = text[0].characters(), *this; }
    Event& s2(ByteString value) { return text[1] = move(value), event.s2 = text[1].characters(), *this; }
    Event& s3(ByteString value) { return text[2] = move(value), event.s3 = text[2].characters(), *this; }
    void send() { s_on_event(&event); }

    GbEvent event {};
    ByteString text[3];
};

struct View {
    AK_ALLOC_WITH_KMALLOC;
    Hub::ViewState state;
    WebView::PageBackingStores stores;
    u64 page_id { 0 };
    bool is_private { false };
    bool visible { false };
    bool is_picture { false };
    bool has_pointer { false };
    double scale { 1 };
    u64 menu { 0 };
    u64 discard_generation { 0 };
    Vector<WebView::ExtensionMenu> extension_menus;
};

HashMap<u64, NonnullOwnPtr<View>>& views()
{
    static auto* map = new HashMap<u64, NonnullOwnPtr<View>>;
    return *map;
}
View* find(u64 id)
{
    auto it = views().find(id);
    return it == views().end() ? nullptr : it->value.ptr();
}

// A frame that GTK still reads from. The compositor gets its buffer back only after the last reader is done.
struct HeldFrame {
    u64 page_id { 0 };
    i32 bitmap_id { -1 };
    u32 readers { 0 };
    bool release_when_done { false };
    RefPtr<Gfx::Bitmap> bitmap;
};
HashMap<u64, HeldFrame>& held_frames()
{
    static auto* map = new HashMap<u64, HeldFrame>;
    return *map;
}
u64 s_next_token = 1;

// The questions of the engine that Globe has yet to answer, by the IDs that Globe's interface knows them by. They are never
// freed, as the engine's library may still say that one was cancelled after the connection is gone.
u64 s_next_question = 1;
template<typename... Values>
class Questions {
public:
    static Questions& the()
    {
        static auto* questions = new Questions;
        return *questions;
    }
    // What is to happen if the engine no longer waits for the answer is given the ID.
    u64 add(IPC::Reply<Values...> reply, Function<void(u64)> on_cancelled = {})
    {
        auto id = s_next_question++;
        reply.on_cancelled([this, id, on_cancelled = move(on_cancelled)] {
            auto cancelled = m_replies.take(id);
            if (cancelled.has_value() && on_cancelled)
                on_cancelled(id);
        });
        m_replies.set(id, move(reply));
        return id;
    }
    void answer(u64 id, Values const&... values)
    {
        if (auto reply = m_replies.take(id); reply.has_value())
            (*reply)(values...);
    }

private:
    HashMap<u64, IPC::Reply<Values...>> m_replies;
};

// The list of choices that a view shows. The page can replace the choices, and then it is a new question to the interface.
struct Choices {
    u64 question { 0 };
    u64 shown { 0 };
    bool suggests { false };
};
HashMap<u64, Choices>& choices()
{
    static auto* map = new HashMap<u64, Choices>;
    return *map;
}

// The histories of pages that were unloaded, by the ID of what the Hub keeps of them.
HashMap<u64, Optional<WebView::SessionHistorySnapshot>>& discarded_histories()
{
    static auto* map = new HashMap<u64, Optional<WebView::SessionHistorySnapshot>>;
    return *map;
}

StringView cursor_name(Gfx::StandardCursor cursor)
{
    using enum Gfx::StandardCursor;
    switch (cursor) {
    case Hidden: return "none"sv;
    case Crosshair: return "crosshair"sv;
    case IBeam: return "text"sv;
    case VerticalIBeam: return "vertical-text"sv;
    case ResizeHorizontal: return "ew-resize"sv;
    case ResizeVertical: return "ns-resize"sv;
    case ResizeDiagonalTLBR: return "nwse-resize"sv;
    case ResizeDiagonalBLTR: return "nesw-resize"sv;
    case ResizeColumn: return "col-resize"sv;
    case ResizeRow: return "row-resize"sv;
    case Hand: return "pointer"sv;
    case Help: return "help"sv;
    case OpenHand: return "grab"sv;
    case Drag: return "grabbing"sv;
    case DragCopy: return "copy"sv;
    case DragLink: return "alias"sv;
    case Move: return "move"sv;
    case Wait: return "wait"sv;
    case Progress: return "progress"sv;
    case Disallowed: return "not-allowed"sv;
    case Eyedropper: return "crosshair"sv;
    case ZoomIn: return "zoom-in"sv;
    case ZoomOut: return "zoom-out"sv;
    default: return "default"sv;
    }
}

// The accent color as a background for selected text, which keeps its own color. As in Ladybird's interface for Qt, it
// becomes a tint where that text would be hard to read on it.
Gfx::Color selection_color(Web::CSS::PreferredColorScheme scheme)
{
    namespace SystemColor = Web::CSS::SystemColor;
    if (scheme == Web::CSS::PreferredColorScheme::Dark) {
        auto selection = SystemColor::canvas(scheme).blend(SystemColor::transform_selection_background_color(s_accent, scheme));
        return SystemColor::canvas_text(scheme).contrast_ratio(selection) >= 4.5 ? s_accent : s_accent.with_alpha(115);
    }
    auto lightness = (max(s_accent.red(), max(s_accent.green(), s_accent.blue())) + min(s_accent.red(), min(s_accent.green(), s_accent.blue()))) / 510.0;
    return lightness < 0.75 ? s_accent.with_alpha(77) : s_accent;
}

Core::AnonymousBuffer system_theme()
{
    auto path = ByteString::formatted("{}/share/Lagom/themes/{}.ini", s_engine_root, s_websites_dark ? "Dark"sv : "Default"sv);
    auto theme = Gfx::load_system_theme(path);
    if (theme.is_error()) {
        warnln("Globe: cannot load {}: {}", path, theme.error());
        return {};
    }
    // The files have selection colors that can hardly be seen on a page, as Ladybird's own interface replaces them.
    using enum Web::CSS::PreferredColorScheme;
    auto buffer = theme.release_value();
    auto set = [&](Gfx::ColorRole role, Gfx::Color color) { buffer.data<Gfx::SystemTheme>()->color[to_underlying(role)] = color.value(); };
    auto scheme = s_websites_dark ? Dark : Light;
    set(Gfx::ColorRole::Selection, selection_color(scheme));
    set(Gfx::ColorRole::LightSelection, selection_color(Light));
    set(Gfx::ColorRole::DarkSelection, selection_color(Dark));
    set(Gfx::ColorRole::InactiveSelection, Web::CSS::SystemColor::inactive_highlight(scheme));
    return buffer;
}

Vector<String>& browser_shortcuts()
{
    static auto* shortcuts = new Vector<String>;
    return *shortcuts;
}

Hub::UIInfo ui_info()
{
    Hub::UIInfo info {};
    info.browser_shortcuts = browser_shortcuts();
    info.interface_color_scheme = s_dark ? Web::CSS::PreferredColorScheme::Dark : Web::CSS::PreferredColorScheme::Light;
    info.supports_selection_clipboard = true;
    info.supports_picture_in_picture = true;
    info.has_spell_checker = Spelling::the().is_available();
    info.spell_checker_learns_for_every_tag = true;
    info.has_location_source = Core::GeolocationProvider::is_available();
    info.supports_private_browsing_windows = true;
    info.supports_client_side_window_decorations = true;
    info.microphone_authorization = WebView::CaptureAuthorization::Authorized;
    info.camera_authorization = WebView::CaptureAuthorization::Authorized;
    info.presentation_drm_format_modifiers = dmabuf_modifiers();
    return info;
}

class Connection;
Connection* s_hub;
RefPtr<Connection> s_connection;

JsonObject option_json(Web::HTML::SelectItemOption const& option)
{
    JsonObject object;
    object.set("id"sv, option.id);
    object.set("label"sv, MUST(String::from_byte_string(narrow(option.label))));
    object.set("selected"sv, option.selected);
    object.set("disabled"sv, option.disabled);
    return object;
}

JsonArray groups_json(Vector<Hub::ExtensionPermissionGroup> const& groups)
{
    JsonArray list;
    for (auto const& group : groups) {
        JsonObject object;
        JsonArray lines;
        for (auto const& line : group.lines)
            lines.must_append(line);
        object.set("heading"sv, group.heading);
        object.set("lines"sv, move(lines));
        list.must_append(move(object));
    }
    return list;
}

ByteString menus_json(Vector<WebView::ExtensionMenu> const& menus)
{
    JsonArray list;
    for (auto const& menu : menus) {
        JsonObject object;
        JsonArray items;
        for (auto const& item : menu.items) {
            JsonObject entry;
            entry.set("id"sv, item.id);
            if (item.parent_id.has_value())
                entry.set("parent"sv, *item.parent_id);
            entry.set("type"sv, item.type);
            entry.set("title"sv, item.title);
            entry.set("enabled"sv, item.enabled);
            entry.set("checked"sv, item.checked);
            items.must_append(move(entry));
        }
        object.set("name"sv, menu.extension_name);
        object.set("items"sv, move(items));
        list.must_append(move(object));
    }
    return list.serialized().to_byte_string();
}

class Connection final : public IPC::ConnectionToServer<HubClientEndpoint, HubServerEndpoint, HubClientDefaults> {
    C_OBJECT_ABSTRACT(Connection)
public:
    explicit Connection(NonnullOwnPtr<IPC::Transport> transport)
        : IPC::ConnectionToServer<HubClientEndpoint, HubServerEndpoint, HubClientDefaults>(*this, move(transport))
    {
    }

    bool initialized { false };
    ByteString settings_json;
    Vector<Hub::DownloadState> downloads;
    u64 next_settings_change { 1 };

    virtual void die() override
    {
        if (exchange(initialized, false))
            Event(GB_EVENT_DISCONNECTED).send();
    }

    u64 open_view(bool is_private, double scale, Optional<u64> page_host)
    {
        Web::DevicePixelRect screen { 0, 0, s_screen.width(), s_screen.height() };
        WebView::ViewImplementation::ScreenRects rects { { screen }, { screen }, 0 };
        auto created = try_create_view({
            .is_private = is_private ? WebView::IsPrivate::Yes : WebView::IsPrivate::No,
            .device_pixel_ratio = scale,
            .maximum_frames_per_second = 60,
            .display_id = {},
            .high_dynamic_range_headroom = {},
            .system_theme = system_theme(),
            .screen_rects = move(rects),
            .owner_view_id = {},
            .page_host_id = page_host,
            .websites_prefer_dark = s_websites_dark,
            .is_tab = true,
        });
        if (created.is_error())
            return 0;
        auto response = created.release_value();
        auto id = response.view_id();
        if (id)
            adopt(id, response.take_state(), is_private, scale);
        return id;
    }

    void adopt(u64 id, bool is_private, double scale)
    {
        auto description = try_view_description(id);
        adopt(id, description.is_error() ? Hub::ViewState {} : description.release_value(), is_private, scale);
    }
    void adopt(u64 id, Hub::ViewState state, bool is_private, double scale)
    {
        auto view = make<View>();
        view->state = move(state);
        view->is_private = is_private;
        view->scale = scale;
        views().set(id, move(view));
        async_view_set_presents_from_cpu_memory(id, !s_accept_dmabuf);
        // The Hub only offers to unload pages whose history is kept here.
        async_view_set_reports_session_history(id, true);
    }

    void report_state(u64 id)
    {
        auto* view = find(id);
        if (!view)
            return;
        auto& state = view->state;
        i64 flags = 0;
        flags |= state.is_loading ? GB_STATE_LOADING : 0;
        flags |= state.can_navigate_back ? GB_STATE_BACK : 0;
        flags |= state.can_navigate_forward ? GB_STATE_FORWARD : 0;
        flags |= state.crash_overlay_active ? GB_STATE_CRASHED : 0;
        flags |= state.visible_tab_indicators.contains_slow(WebView::TabIndicator::PlayingAudio) ? GB_STATE_AUDIO : 0;
        flags |= state.page_mute_state == Web::HTML::MuteState::Muted ? GB_STATE_MUTED : 0;
        Event event(GB_EVENT_STATE, id);
        event.s1(state.displayed_url.serialize().to_byte_string()).s2(narrow(state.title)).nums(flags).x(state.zoom_level);
        if (state.crash_overlay_active)
            event.s3(state.crash_overlay_is_for_memory_limit ? "memory" : "crash");
        event.send();
    }

    void release_or_defer(u64 page_id, i32 bitmap_id)
    {
        if (bitmap_id < 0)
            return;
        for (auto& [token, held] : held_frames()) {
            if (held.page_id == page_id && held.bitmap_id == bitmap_id && held.readers) {
                held.release_when_done = true;
                return;
            }
        }
        async_release_backing_store(page_id, bitmap_id);
    }

    // ^HubClient: tabs
    virtual void view_state_changed(u64 id, Hub::ViewState state) override
    {
        if (auto* view = find(id)) {
            view->state = move(state);
            report_state(id);
        }
    }
    virtual void view_load_finish(u64 id, URL::URL url) override { Event(GB_EVENT_LOAD_FINISH, id).s1(url.serialize().to_byte_string()).send(); }
    virtual void view_visited_page(u64 id, URL::URL url, Optional<String> title, WebView::HistoryVisitTransition) override
    {
        auto* view = find(id);
        auto address = WebView::normalize_url_for_history(url);
        if (view && !view->is_private && address.has_value())
            Event(GB_EVENT_VISIT, id).s1(address->to_byte_string()).s2(title.value_or({}).to_byte_string()).send();
    }
    virtual void view_visited_page_title_change(u64 id, URL::URL url, String title) override
    {
        auto* view = find(id);
        auto address = WebView::normalize_url_for_history(url);
        if (view && !view->is_private && address.has_value())
            Event(GB_EVENT_VISIT_TITLE, id).s1(address->to_byte_string()).s2(title.to_byte_string()).send();
    }
    virtual void view_favicon_change(u64 id, Optional<Gfx::ShareableBitmap> favicon, Optional<URL::URL>, Vector<URL::URL>) override
    {
        Event event(GB_EVENT_FAVICON, id);
        RefPtr<Gfx::Bitmap> bitmap;
        if (favicon.has_value() && favicon->is_valid()) {
            bitmap = favicon->bitmap();
            event.nums(bitmap->width(), bitmap->height(), bitmap->pitch());
            event.event.data = bitmap->scanline_u8(0);
        }
        event.send();
    }
    virtual void view_link_hover(u64 id, URL::URL url) override { Event(GB_EVENT_LINK_HOVER, id).s1(url.serialize().to_byte_string()).send(); }
    virtual void view_link_unhover(u64 id) override { Event(GB_EVENT_LINK_HOVER, id).send(); }
    virtual void view_cursor_change(u64 id, Gfx::Cursor cursor) override
    {
        auto name = cursor.visit([](Gfx::StandardCursor standard) { return cursor_name(standard); }, [](Gfx::ImageCursor const&) { return "default"sv; });
        Event(GB_EVENT_CURSOR, id).s1(name).send();
    }
    virtual void view_enter_tooltip_area(u64 id, ByteString text) override { Event(GB_EVENT_TOOLTIP, id).s1(move(text)).send(); }
    virtual void view_leave_tooltip_area(u64 id) override { Event(GB_EVENT_TOOLTIP, id).send(); }
    virtual void view_discard(u64 id, u64 generation) override
    {
        if (auto* view = find(id))
            view->discard_generation = generation;
        Event(GB_EVENT_DISCARD, id).send();
    }
    virtual void view_close(u64 id) override { Event(GB_EVENT_CLOSE, id).send(); }
    virtual void view_activate_tab(u64 id) override { Event(GB_EVENT_ACTIVATE, id).send(); }
    virtual void view_activate_tab_and_window(u64 id) override { Event(GB_EVENT_ACTIVATE, id).send(); }
    virtual void app_focus_view_from_notification(u64 id) override { Event(GB_EVENT_ACTIVATE, id).send(); }
    virtual void view_page_background_color_change(u64, Gfx::Color) override { }
    virtual void view_find_in_page(u64 id, size_t index, Optional<size_t> total) override
    {
        Event(GB_EVENT_FIND_RESULT, id).nums(static_cast<i64>(index), total.has_value() ? static_cast<i64>(*total) : -1).send();
    }
    virtual void view_input_method_state_change(u64 id) override
    {
        auto* view = find(id);
        if (!view)
            return;
        auto& input = view->state.input_method_state;
        auto rect = input.caret_rect.value_or({});
        Event(GB_EVENT_INPUT_METHOD, id).nums(input.is_enabled, rect.x().value(), rect.y().value(), rect.height().value()).send();
    }
    virtual void view_show_validation_message(u64 id, Gfx::IntPoint, Utf16String message) override { Event(GB_EVENT_VALIDATION, id).s1(narrow(message)).send(); }
    virtual void view_fullscreen_window(u64 id) override { Event(GB_EVENT_FULLSCREEN, id).nums(1).send(); }
    virtual void view_exit_fullscreen_window(u64 id) override { Event(GB_EVENT_FULLSCREEN, id).nums(0).send(); }

    // ^HubClient: new tabs and windows
    void open_tab(URL::URL const& url, bool activate, WebView::IsPrivate is_private, bool window, u64 source = 0)
    {
        Event(GB_EVENT_NEW_TAB, source).nums(activate, is_private == WebView::IsPrivate::Yes, window).s1(url.serialize().to_byte_string()).send();
    }
    void open_navigation(Web::HTML::PreparedNavigationDescriptor navigation, bool activate, WebView::IsPrivate is_private, bool window, u64 source)
    {
        auto secret = is_private == WebView::IsPrivate::Yes;
        auto* parent = find(source);
        auto id = open_view(secret, parent ? parent->scale : 1, {});
        if (!id)
            return async_release_held_navigation(navigation.navigation_id);
        Event(GB_EVENT_NEW_TAB, source).id(id).nums(activate, secret, window).send();
        async_view_load_held_navigation(id, navigation.navigation_id);
    }
    virtual void view_open_new_view(u64 id, u64 new_id, Hub::ViewState state, Web::HTML::ActivateTab activate, Web::HTML::WebViewHints hints) override
    {
        auto* parent = find(id);
        auto secret = parent && parent->is_private;
        adopt(new_id, move(state), secret, parent ? parent->scale : 1);
        Event(GB_EVENT_NEW_TAB, id).id(new_id).nums(activate == Web::HTML::ActivateTab::Yes, secret, hints.popup).send();
    }
    virtual void app_open_url_in_new_tab(URL::URL url, Web::HTML::ActivateTab activate, Optional<u64> source, WebView::IsPrivate is_private) override
    {
        open_tab(url, activate == Web::HTML::ActivateTab::Yes, is_private, false, source.value_or(0));
    }
    virtual void app_open_url_in_new_window(URL::URL url, WebView::IsPrivate is_private) override { open_tab(url, true, is_private, true); }
    virtual void app_open_url_in_new_tab_from_notification(URL::URL url, Optional<u64> id, WebView::IsPrivate is_private) override { open_tab(url, true, is_private, false, id.value_or(0)); }
    virtual void app_open_navigation_in_new_tab(Web::HTML::PreparedNavigationDescriptor navigation, Web::HTML::ActivateTab activate, Optional<u64> source, WebView::IsPrivate is_private) override
    {
        open_navigation(move(navigation), activate == Web::HTML::ActivateTab::Yes, is_private, false, source.value_or(0));
    }
    virtual void app_open_navigation_in_new_window(Web::HTML::PreparedNavigationDescriptor navigation, WebView::IsPrivate is_private) override
    {
        open_navigation(move(navigation), true, is_private, true, 0);
    }
    virtual void app_open_new_tab(Vector<URL::URL> urls) override
    {
        for (auto& url : urls)
            open_tab(url, true, WebView::IsPrivate::No, false);
    }
    virtual void app_open_urls_in_new_tabs(Vector<URL::URL> urls) override { app_open_new_tab(move(urls)); }
    virtual void app_open_new_window(Vector<URL::URL> urls, WebView::IsPrivate is_private) override
    {
        for (auto& url : urls)
            open_tab(url, true, is_private, true);
    }
    virtual void app_open_view_in_new_tab(u64 new_id, Optional<u64> source, WebView::IsPrivate is_private, Web::HTML::ActivateTab activate) override
    {
        auto secret = is_private == WebView::IsPrivate::Yes;
        auto* parent = source.has_value() ? find(*source) : nullptr;
        adopt(new_id, secret, parent ? parent->scale : 1);
        Event(GB_EVENT_NEW_TAB, source.value_or(0)).id(new_id).nums(activate == Web::HTML::ActivateTab::Yes, secret, 0).send();
    }

    // ^HubClient: frames
    virtual void view_install_backing_stores(u64 id, u64 page_id, Vector<i32> ids, Vector<Gfx::SharedImage> images) override
    {
        auto front = ids.is_empty() ? -1 : ids.first();
        auto* view = find(id);
        if (!view) {
            release_or_defer(page_id, front);
            return;
        }
        if (auto result = view->stores.install(move(ids), move(images)); result.is_error()) {
            warnln("Globe: cannot import frames: {}", result.error());
            release_or_defer(page_id, front);
            return;
        }
        view->page_id = page_id;
        // Buffers of a better size replace those that were larger than needed after a resize. Out of sight, the page
        // paints nothing into them, and the last frame would keep one of the old ones.
        if (!view->visible && view->stores.displayed_frame().has_value()) {
            view->stores.clear_backup();
            Event(GB_EVENT_FRAME_RETIRED, id).send();
        }
    }
    virtual void view_add_backing_stores(u64 id, Vector<i32> ids, Vector<Gfx::SharedImage> images) override
    {
        if (auto* view = find(id)) {
            if (auto result = view->stores.add(move(ids), move(images)); result.is_error())
                warnln("Globe: cannot import more frames: {}", result.error());
        }
    }
    virtual void view_retire_backing_stores(u64 id, Vector<i32> ids) override
    {
        auto* view = find(id);
        if (!view)
            return;
        auto had_frame = view->stores.has_usable_front_bitmap();
        view->stores.retire(ids);
        if (had_frame && !view->stores.has_usable_front_bitmap())
            Event(GB_EVENT_FRAME_RETIRED, id).send();
    }
    virtual void view_present_backing_store(u64 id, u64 page_id, i32 bitmap_id, Gfx::IntSize size, double ratio) override
    {
        auto* view = find(id);
        if (!view) {
            release_or_defer(page_id, bitmap_id);
            return;
        }
        auto result = view->stores.present(bitmap_id, size, ratio);
        release_or_defer(page_id, result.bitmap_id_to_release);
    }
    virtual void view_accept_presented_backing_store(u64 id, i32, Gfx::IntRect) override
    {
        if (auto* view = find(id))
            send_frame(id, *view);
    }
    virtual void view_keep_front_backing_store_as_backup(u64 id) override
    {
        if (auto* view = find(id))
            view->stores.keep_front_as_backup();
    }
    virtual void view_clear_backup_backing_store(u64 id) override
    {
        if (auto* view = find(id))
            view->stores.clear_backup();
    }
    virtual void view_clear_backing_stores(u64 id) override
    {
        if (auto* view = find(id))
            view->stores.clear();
    }

    void send_frame(u64 id, View& view)
    {
        auto shown = view.stores.displayed_frame();
        if (!shown.has_value() || !shown->shared_image_buffer || shown->size.is_empty())
            return;
        GbFrame frame {};
        frame.view = id;
        frame.width = shown->size.width();
        frame.height = shown->size.height();
        HeldFrame held { view.page_id, shown->bitmap_id.value_or(-1), 1, false, nullptr };

        if (auto const* dmabuf = shown->shared_image_buffer->linux_dmabuf_handle()) {
            if (!s_accept_dmabuf || dmabuf->planes.size() > 4)
                return;
            frame.fourcc = dmabuf->drm_format;
            frame.modifier = dmabuf->modifier;
            frame.buffer_width = dmabuf->size.width();
            frame.buffer_height = dmabuf->size.height();
            frame.n_planes = dmabuf->planes.size();
            for (size_t i = 0; i < dmabuf->planes.size(); ++i) {
                auto const& plane = dmabuf->planes[i];
                frame.fds[i] = fcntl(dmabuf->objects[plane.object_index].fd(), F_DUPFD_CLOEXEC, 3);
                if (frame.fds[i] < 0) {
                    // Too many files are open. Another frame will come.
                    while (i > 0)
                        ::close(frame.fds[--i]);
                    return;
                }
                frame.offsets[i] = plane.offset;
                frame.strides[i] = plane.pitch;
            }
        } else {
            held.bitmap = shown->shared_image_buffer->bitmap_if_present();
            if (!held.bitmap)
                return;
            frame.width = min(frame.width, held.bitmap->width());
            frame.height = min(frame.height, held.bitmap->height());
            frame.stride = static_cast<i32>(held.bitmap->pitch());
            frame.pixels = held.bitmap->scanline_u8(0);
        }
        frame.token = s_next_token++;
        held_frames().set(frame.token, move(held));
        s_on_frame(&frame);
    }

    void done_reading(u64 token)
    {
        auto taken = held_frames().take(token);
        if (!taken.has_value() || !taken->release_when_done)
            return;
        release_or_defer(taken->page_id, taken->bitmap_id);
    }

    // ^HubClient: input
    virtual void view_finish_handling_key_event(u64 id, u64 input_id, Web::KeyEvent event) override
    {
        if (event.type == Web::KeyEvent::Type::KeyDown)
            Event(GB_EVENT_KEY_UNHANDLED, id).id(input_id).send();
    }
    virtual void view_finish_handling_mouse_event(u64 id, u64, Web::MouseEvent event, Web::EventResult result) override
    {
        if (auto* view = find(id); view && view->is_picture && event.type == Web::MouseEvent::Type::MouseDown)
            Event(GB_EVENT_PICTURE_PRESS, id).nums(result == Web::EventResult::Cancelled).send();
        if (result == Web::EventResult::NothingToScroll && event.wheel_delta_x != 0)
            Event(GB_EVENT_NOTHING_TO_SCROLL, id).nums(event.wheel_delta_x < 0 ? -1 : 1).send();
    }

    // ^HubClient: dialogs
    static Function<void(u64)> withdraw(GbEventKind kind, u64 view, i64 what = 0)
    {
        return [=](u64 id) { Event(kind, view).id(id).nums(what).send(); };
    }
    virtual void view_request_alert(u64 id, URL::Origin, Utf16String message, IPC::Reply<> reply) override
    {
        auto question = Questions<>::the().add(move(reply), withdraw(GB_EVENT_DISMISS_DIALOG, id));
        Event(GB_EVENT_ALERT, id).id(question).s1(narrow(message)).send();
    }
    virtual void view_request_confirm(u64 id, URL::Origin, Utf16String message, IPC::Reply<bool> reply) override
    {
        auto question = Questions<bool>::the().add(move(reply), withdraw(GB_EVENT_DISMISS_DIALOG, id));
        Event(GB_EVENT_CONFIRM, id).id(question).s1(narrow(message)).send();
    }
    virtual void view_request_prompt(u64 id, URL::Origin, Utf16String message, Utf16String value, IPC::Reply<Optional<Utf16String>> reply) override
    {
        auto question = Questions<Optional<Utf16String>>::the().add(move(reply), withdraw(GB_EVENT_DISMISS_DIALOG, id));
        Event(GB_EVENT_PROMPT, id).id(question).s1(narrow(message)).s2(narrow(value)).send();
    }
    virtual void view_request_accept_dialog(u64 id) override { Event(GB_EVENT_DISMISS_DIALOG, id).nums(1).send(); }
    virtual void view_request_dismiss_dialog(u64 id) override { Event(GB_EVENT_DISMISS_DIALOG, id).nums(0).send(); }
    virtual void view_request_before_unload(u64 id, String, IPC::Reply<bool> reply) override
    {
        Event(GB_EVENT_BEFORE_UNLOAD, id).id(Questions<bool>::the().add(move(reply), withdraw(GB_EVENT_DISMISS_DIALOG, id))).send();
    }
    virtual void view_request_external_url_confirmation(u64 id, URL::URL url, URL::Origin, String application, IPC::Reply<bool> reply) override
    {
        auto question = Questions<bool>::the().add(move(reply), withdraw(GB_EVENT_DISMISS_DIALOG, id));
        Event(GB_EVENT_EXTERNAL_URL, id).id(question).s1(url.serialize().to_byte_string()).s2(application.to_byte_string()).send();
    }
    virtual void view_request_permission(u64 id, WebView::PermissionPromptRequest request, IPC::Reply<Web::Permissions::PromptOutcome> reply) override
    {
        async_view_did_show_permission_prompt(id, request);
        auto question = Questions<Web::Permissions::PromptOutcome>::the().add(move(reply), withdraw(GB_EVENT_CANCEL_PERMISSION, id));
        Event(GB_EVENT_PERMISSION, id).id(question).nums(to_underlying(request.name)).s1(request.top_level_origin.serialize().to_byte_string()).send();
    }
    virtual void view_request_paste_confirmation(u64 id, IPC::Reply<bool> reply) override
    {
        Event(GB_EVENT_PASTE_CONFIRM, id).id(Questions<bool>::the().add(move(reply), withdraw(GB_EVENT_DISMISS_DIALOG, id))).send();
    }
    virtual void view_request_authentication(u64 id, URL::URL url, bool, IPC::Reply<Optional<Utf16String>, Utf16String> reply) override
    {
        auto question = Questions<Optional<Utf16String>, Utf16String>::the().add(move(reply), withdraw(GB_EVENT_CANCEL_AUTH, id));
        Event(GB_EVENT_AUTH, id).id(question).s1(url.serialize().to_byte_string()).send();
    }
    virtual void view_request_color_picker(u64 id, u64 picker, Color color) override { Event(GB_EVENT_COLOR_PICKER, id).id(picker).nums(color.value()).send(); }
    virtual void view_request_date_picker(u64 id, Utf16String type, Utf16String value, Utf16String, Utf16String, IPC::Reply<Optional<Utf16String>> reply) override
    {
        auto question = Questions<Optional<Utf16String>>::the().add(move(reply), withdraw(GB_EVENT_WITHDRAW_PICKER, id, 2));
        Event(GB_EVENT_DATE_PICKER, id).id(question).s1(narrow(type)).s2(narrow(value)).send();
    }
    virtual void view_request_file_picker(u64 id, Web::HTML::FileFilter filter, Web::HTML::AllowMultipleFiles multiple, IPC::Reply<Vector<Web::HTML::SelectedFile>> reply) override
    {
        StringBuilder text;
        for (auto const& entry : filter.filters) {
            entry.visit(
                [&](Web::HTML::FileFilter::FileType type) {
                    using enum Web::HTML::FileFilter::FileType;
                    text.append(type == Audio ? "audio/*"sv : type == Image ? "image/*"sv : "video/*"sv);
                },
                [&](Web::HTML::FileFilter::MimeType const& mime) { text.append(narrow(mime.value)); },
                [&](Web::HTML::FileFilter::Extension const& extension) { text.appendff(".{}", narrow(extension.value)); });
            text.append('\n');
        }
        auto question = Questions<Vector<Web::HTML::SelectedFile>>::the().add(move(reply), withdraw(GB_EVENT_WITHDRAW_PICKER, id, 0));
        Event(GB_EVENT_FILE_PICKER, id).id(question).nums(multiple == Web::HTML::AllowMultipleFiles::Yes).s1(text.to_byte_string()).send();
    }
    virtual void view_withdraw_color_picker(u64 id) override { Event(GB_EVENT_WITHDRAW_PICKER, id).nums(1).send(); }
    void show_choices(u64 id, Gfx::IntRect rect, Vector<Web::HTML::SelectItem> const& items)
    {
        JsonArray list;
        for (auto const& item : items) {
            item.visit(
                [&](Web::HTML::SelectItemOption const& option) { list.must_append(option_json(option)); },
                [&](Web::HTML::SelectItemOptionGroup const& group) {
                    JsonObject object;
                    JsonArray children;
                    for (auto const& option : group.items)
                        children.must_append(option_json(option));
                    object.set("group"sv, MUST(String::from_byte_string(narrow(group.label))));
                    object.set("items"sv, move(children));
                    list.must_append(move(object));
                },
                [&](Web::HTML::SelectItemSeparator const&) { list.must_append(JsonObject {}); },
                [&](Web::HTML::DataListSuggestion const& suggestion) {
                    JsonObject object;
                    auto const& label = suggestion.label.is_empty() ? suggestion.value : suggestion.label;
                    object.set("id"sv, suggestion.id);
                    object.set("label"sv, MUST(String::from_byte_string(narrow(label))));
                    object.set("selected"sv, suggestion.highlighted);
                    list.must_append(move(object));
                });
        }
        auto shown = s_next_question++;
        auto& choice = choices().find(id)->value;
        choice.shown = shown;
        Event(GB_EVENT_SELECT, id).id(shown).x(choice.suggests).nums(rect.x(), rect.y(), rect.width(), rect.height()).s1(list.serialized().to_byte_string()).send();
    }
    virtual void view_request_select_dropdown(u64 id, Gfx::IntRect rect, float, Vector<Web::HTML::SelectItem> items, IPC::Reply<Optional<u32>> reply) override
    {
        auto question = Questions<Optional<u32>>::the().add(move(reply), [id](u64 question) {
            // Another list may be there by now.
            if (auto current = choices().get(id); !current.has_value() || current->question != question)
                return;
            choices().remove(id);
            Event(GB_EVENT_CLOSE_SELECT, id).send();
        });
        choices().set(id, { question, 0, !items.is_empty() && items.first().has<Web::HTML::DataListSuggestion>() });
        show_choices(id, rect, items);
    }
    virtual void view_update_select_dropdown(u64 id, Gfx::IntRect rect, float, Vector<Web::HTML::SelectItem> items) override
    {
        if (choices().contains(id))
            show_choices(id, rect, items);
    }
    virtual void view_request_context_menu(u64 id, WebView::ContextMenuRequest request) override
    {
        auto* view = find(id);
        if (!view)
            return;
        if (request.misspelled_word.has_value()) {
            StringBuilder guesses;
            for (auto const& guess : request.spelling_guesses)
                guesses.appendff("{}\n", guess);
            Event(GB_EVENT_SPELLING, id).s1(narrow(*request.misspelled_word)).s2(guesses.to_byte_string()).send();
        }
        Event event(GB_EVENT_CONTEXT_MENU, id);
        i64 flags = 0;
        flags |= request.is_editable ? GB_MENU_EDITABLE : 0;
        flags |= request.image_can_be_copied ? GB_MENU_IMAGE_COPY : 0;
        flags |= request.can_inspect_element ? GB_MENU_INSPECT : 0;
        flags |= request.makes_link_to_highlight ? GB_MENU_HIGHLIGHT : 0;
        flags |= view->state.can_undo ? GB_MENU_CAN_UNDO : 0;
        flags |= view->state.can_redo ? GB_MENU_CAN_REDO : 0;
        if (request.link_url.has_value()) {
            flags |= GB_MENU_LINK;
            event.s1(WebView::url_text_to_copy(*request.link_url));
        }
        if (request.kind == WebView::ContextMenuKind::Image && request.resource_url.has_value()) {
            flags |= GB_MENU_IMAGE;
            event.s2(request.resource_url->serialize().to_byte_string());
        } else if (request.media.has_value()) {
            auto const& media = *request.media;
            flags |= GB_MENU_MEDIA;
            flags |= media.is_video ? GB_MENU_VIDEO : 0;
            flags |= media.is_playing ? GB_MENU_PLAYS : 0;
            flags |= media.is_muted ? GB_MENU_MUTED : 0;
            flags |= media.has_user_agent_controls ? GB_MENU_CONTROLS : 0;
            flags |= media.is_looping ? GB_MENU_LOOPS : 0;
            flags |= media.is_fullscreen ? GB_MENU_FILLS_SCREEN : 0;
            flags |= media.is_picture_in_picture ? GB_MENU_IS_PICTURE : 0;
            flags |= media.can_enter_picture_in_picture ? GB_MENU_CAN_BE_PICTURE : 0;
            if (media.playback_rate.has_value()) {
                flags |= GB_MENU_SPEED;
                event.x(*media.playback_rate);
            }
            if (media.media_url.has_value())
                event.s2(media.media_url->serialize().to_byte_string());
        }
        if (request.selected_text.has_value())
            event.s3(request.selected_text->to_byte_string());
        view->menu = request.id;
        flags |= request.extension_menus.is_empty() ? 0 : GB_MENU_EXTENSIONS;
        view->extension_menus = move(request.extension_menus);
        event.nums(request.widget_position.x(), request.widget_position.y(), flags).send();
    }
    virtual void view_did_make_link_to_highlight(u64 id, Optional<URL::URL> url) override
    {
        Event event(GB_EVENT_HIGHLIGHT, id);
        if (url.has_value())
            event.s1(WebView::url_text_to_copy(*url));
        event.send();
    }
    virtual void view_finish_handling_drag_event(u64 id, u64 input_id, Web::DragEvent event) override
    {
        if (event.type == Web::DragEvent::Type::Drop)
            Event(GB_EVENT_DROP_UNUSED, id).id(input_id).send();
    }
    virtual void view_screen_wake_lock_state_changed(u64 id, Web::ScreenWakeLockState state) override
    {
        Event(GB_EVENT_AWAKE, id).nums(state == Web::ScreenWakeLockState::Acquired).send();
    }

    virtual void view_pointer_lock_change(u64 id, bool locked, String) override
    {
        if (auto* view = find(id))
            view->has_pointer = locked;
        Event(GB_EVENT_POINTER_LOCK, id).nums(locked).send();
    }

    // ^HubClient: spelling
    virtual void spell_checker_check(i64 document, Utf16String text, IPC::Reply<Vector<Web::SpellingError>> reply) override { reply(Spelling::the().check(document, text)); }
    virtual void spell_checker_guesses(i64, Utf16String word, IPC::Reply<Vector<Utf16String>> reply) override { reply(Spelling::the().guesses(word)); }
    virtual void spell_checker_ignore(i64 document, Utf16String word) override { Spelling::the().ignore(document, word); }
    virtual void spell_checker_learn(i64, Utf16String word) override { Spelling::the().learn(word); }
    virtual void spell_checker_close_document(i64 document) override { Spelling::the().forget(document); }
    virtual void spell_checker_suggest(i64, Utf16String, u32, IPC::Reply<Optional<Web::WritingSuggestion>> reply) override { reply({}); }
    virtual void spell_checker_find_text_replacement(i64, Utf16String, IPC::Reply<Optional<Web::TextReplacement>> reply) override { reply({}); }

    // ^HubClient: gamepads, which are looked for once a page asks
    virtual void gamepad_start(bool ignore_system_gamepads) override
    {
        if (m_gamepads)
            return;
        m_gamepads = make<Gamepad::SDLGamepadSource>(ignore_system_gamepads ? Gamepad::IgnoreSystemGamepads::Yes : Gamepad::IgnoreSystemGamepads::No);
        m_gamepads->on_gamepad_connected = [this](auto description, auto state) { async_gamepad_connected(description, state); };
        m_gamepads->on_gamepad_disconnected = [this](auto handle) { async_gamepad_disconnected(handle); };
        m_gamepads->on_gamepad_states_changed = [this](auto states) {
            if (!states.is_empty())
                async_gamepad_states_changed(states);
        };
        m_gamepads->start();
    }
    virtual void gamepad_set_polling(bool on) override
    {
        if (m_gamepads)
            m_gamepads->set_polling(on);
    }
    virtual void gamepad_rumble(u32 handle, u16 low, u16 high, u32 milliseconds) override
    {
        if (m_gamepads)
            m_gamepads->rumble(handle, low, high, milliseconds);
    }
    virtual void gamepad_rumble_triggers(u32 handle, u16 left, u16 right, u32 milliseconds) override
    {
        if (m_gamepads)
            m_gamepads->rumble_triggers(handle, left, right, milliseconds);
    }

    // ^HubClient: Picture in Picture
    virtual void pip_open(u64 id, u64 owner, Gfx::IntSize video) override { Event(GB_EVENT_PICTURE_OPEN, owner).id(id).nums(video.width(), video.height()).send(); }
    virtual void pip_hide(u64 id) override { Event(GB_EVENT_PICTURE_HIDE, id).send(); }
    virtual void pip_set_video_size(u64 id, Gfx::IntSize video) override { Event(GB_EVENT_PICTURE_SIZE, id).nums(video.width(), video.height()).send(); }
    virtual void pip_close(u64 id) override { Event(GB_EVENT_PICTURE_CLOSE, id).send(); }
    virtual void view_picture_in_picture_control_activated(u64 id, Compositing::PictureInPictureControl control) override
    {
        Event(GB_EVENT_PICTURE_CONTROL, id).nums(control == Compositing::PictureInPictureControl::BackToTab).send();
    }

    // ^HubClient: media that plays
    virtual void media_session_update(Optional<Web::MediaSession::MediaSessionState> state) override
    {
        if (!state.has_value()) {
            m_art = nullptr;
            Event(GB_EVENT_MEDIA).send();
            return;
        }
        // It comes with each change of the state.
        auto same = [](auto const& a, auto const& b) {
            return a == b || (a && b && a->size() == b->size() && a->pitch() == b->pitch() && !memcmp(a->scanline_u8(0), b->scanline_u8(0), a->pitch() * a->height()));
        };
        if (!same(m_art, state->artwork)) {
            m_art = state->artwork;
            Event art(GB_EVENT_MEDIA_ART);
            if (m_art) {
                art.nums(m_art->width(), m_art->height(), m_art->pitch());
                art.event.data = m_art->scanline_u8(0);
            }
            art.send();
        }
        auto plays = state->playback_state == Web::Bindings::MediaSessionPlaybackState::Playing;
        i64 length = -1, position = -1, actions = 0;
        double rate = 1;
        auto microseconds = [](double seconds) { return static_cast<i64>(clamp(seconds, 0.0, 1e9) * 1e6); };
        if (state->position.has_value()) {
            rate = state->position->playback_rate;
            if (state->position->duration < 1e9)
                length = microseconds(state->position->duration);
            auto passed = plays ? (MonotonicTime::now() - state->position->last_position_updated_time).to_microseconds() / 1e6 * rate : 0;
            position = microseconds(state->position->position + passed);
        }
        for (auto action : state->supported_actions)
            actions |= 1ll << to_underlying(action);
        // The engine hides what plays in a private window behind its own name.
        auto title = state->title == "Ladybird"sv ? "Globe"_string : state->title;
        Event(GB_EVENT_MEDIA).id(1).nums(plays, length, position, actions).x(rate).s1(title.to_byte_string()).s2(state->artist.to_byte_string()).s3(state->album.to_byte_string()).send();
    }

    // ^HubClient: location
    Core::GeolocationProvider* location()
    {
        if (m_location)
            return m_location.ptr();
        auto provider = Core::GeolocationProvider::create();
        if (provider.is_error()) {
            warnln("Globe: there is no location: {}", provider.error());
            return nullptr;
        }
        m_location = provider.release_value();
        m_location->on_authorization_change = [this] { async_geolocation_authorization_changed(m_location->authorization()); };
        async_geolocation_authorization_changed(m_location->authorization());
        return m_location.ptr();
    }
    static Core::GeolocationError no_location() { return { Core::GeolocationError::Type::PositionUnavailable, "The location is not available"_string }; }
    virtual void geolocation_start() override { (void)location(); }
    virtual void geolocation_request_position(IPC::Reply<Hub::GeolocationResult> reply) override
    {
        auto* provider = location();
        if (!provider)
            return reply(no_location());
        auto id = Questions<Hub::GeolocationResult>::the().add(move(reply), [](u64 id) {
            if (!s_hub)
                return;
            if (auto request = s_hub->m_location_requests.take(id); request.has_value())
                s_hub->m_location->cancel_current_position_request(*request);
        });
        auto finish = [this, id](Hub::GeolocationResult result) {
            m_location_requests.remove(id);
            Questions<Hub::GeolocationResult>::the().answer(id, result);
        };
        auto request = provider->request_current_position(
            [finish](Core::GeolocationCoordinates coordinates) { finish(move(coordinates)); },
            [finish](Core::GeolocationError error) { finish(move(error)); });
        if (request.is_error())
            return finish(request.release_error());
        m_location_requests.set(id, request.value());
    }
    virtual void geolocation_start_watching(u64 id) override
    {
        auto* provider = location();
        if (!provider)
            return async_geolocation_error(id, no_location());
        auto watch = provider->start_watching_position(
            [this, id](Core::GeolocationCoordinates coordinates) { async_geolocation_position(id, coordinates); },
            [this, id](Core::GeolocationError error) { async_geolocation_error(id, error); });
        if (watch.is_error())
            return async_geolocation_error(id, watch.release_error());
        m_location_watches.set(id, watch.value());
    }
    virtual void geolocation_stop_watching(u64 id) override
    {
        if (auto watch = m_location_watches.take(id); watch.has_value())
            m_location->stop_watching_position(*watch);
    }

    // What Globe has no interface for is declined, so that the page is not left waiting.
    virtual void view_request_passkey_choice(u64 id, WebView::PasskeyChoiceKind kind, String site, Vector<Utf16String> options, IPC::Reply<Optional<u32>> reply) override
    {
        JsonArray list;
        for (auto const& option : options)
            list.must_append(String::from_utf8_with_replacement_character(narrow(option)));
        auto question = Questions<Optional<u32>>::the().add(move(reply), withdraw(GB_EVENT_PASSKEY_DISMISS, id));
        Event(GB_EVENT_PASSKEY_CHOICE, id).id(question).nums(to_underlying(kind)).s1(site.to_byte_string()).s2(list.serialized().to_byte_string()).send();
    }
    virtual void view_request_security_key_prompt(u64 id, WebView::SecurityKeyPromptKind kind, String site, ByteBuffer qr_code, IPC::Reply<> reply) override
    {
        auto question = Questions<>::the().add(move(reply), withdraw(GB_EVENT_PASSKEY_DISMISS, id));
        Event event(GB_EVENT_SECURITY_KEY, id);
        event.id(question).nums(to_underlying(kind), static_cast<i64>(qr_code.size())).s1(site.to_byte_string());
        if (!qr_code.is_empty())
            event.event.data = qr_code.data();
        event.send();
    }
    virtual void view_update_phone_prompt(u64 id, WebView::PhonePromptState state) override { Event(GB_EVENT_PHONE_PROMPT, id).nums(to_underlying(state)).send(); }
    virtual void view_dismiss_passkey_prompt(u64 id) override { Event(GB_EVENT_PASSKEY_DISMISS, id).send(); }
    virtual void view_request_pin(u64 id, WebView::PinPromptReason reason, String site, IPC::Reply<Optional<String>> reply) override
    {
        auto question = Questions<Optional<String>>::the().add(move(reply), withdraw(GB_EVENT_PASSKEY_DISMISS, id));
        Event(GB_EVENT_PIN, id).id(question).nums(to_underlying(reason)).s1(site.to_byte_string()).send();
    }
    virtual void view_show_passkey_message(u64 id, WebView::PasskeyMessage message, String site) override { Event(GB_EVENT_PASSKEY_MESSAGE, id).nums(to_underlying(message)).s1(site.to_byte_string()).send(); }
    virtual void view_request_screenshot(u64 id) override { Event(GB_EVENT_SCREENSHOT, id).send(); }

    // ^HubClient: what extensions ask of the interface
    virtual void extension_idle_time(IPC::Reply<u64> reply) override
    {
        Event(GB_EVENT_PLACES).id(Questions<u64>::the().add(move(reply))).nums(GB_PLACES_IDLE_TIME).send();
    }
    virtual void extension_history_search(WebView::ExtensionHistorySearch search, IPC::Reply<Vector<WebView::ExtensionHistoryPage>> reply) override
    {
        auto question = Questions<Vector<WebView::ExtensionHistoryPage>>::the().add(move(reply));
        Event(GB_EVENT_PLACES).id(question).nums(GB_PLACES_HISTORY, search.visited_since.milliseconds_since_epoch(), search.visited_until.milliseconds_since_epoch(), search.max_results).s1(search.text.to_byte_string()).send();
    }
    virtual void extension_bookmarks_read(IPC::Reply<String> reply) override
    {
        Event(GB_EVENT_PLACES).id(Questions<String>::the().add(move(reply))).nums(GB_PLACES_BOOKMARKS).send();
    }
    virtual void extension_read_closed_tabs(IPC::Reply<String> reply) override
    {
        Event(GB_EVENT_PLACES).id(Questions<String>::the().add(move(reply))).nums(GB_PLACES_CLOSED_TABS).send();
    }
    virtual void extension_restore_closed_tab(Optional<u64> tab, IPC::Reply<Optional<String>, u64> reply) override
    {
        auto question = Questions<Optional<String>, u64>::the().add(move(reply));
        Event(GB_EVENT_PLACES).id(question).nums(GB_PLACES_RESTORE_TAB, tab.has_value(), static_cast<i64>(tab.value_or(0))).send();
    }
    virtual void external_url_resolve_handler(URL::URL url, IPC::Reply<Optional<u64>, String, bool> reply) override
    {
        auto handled = first_is_one_of(url.scheme(), "mailto"sv, "tel"sv, "magnet"sv, "sms"sv, "xmpp"sv);
        // The desktop finds the app again when it is opened, so there is nothing for the ID to name.
        reply(handled ? Optional<u64> { 1 } : Optional<u64> {}, "another app"_string, false);
    }
    virtual void external_url_launch(u64, URL::URL url, IPC::Reply<bool> reply) override
    {
        GError* error = nullptr;
        auto launched = g_app_info_launch_default_for_uri(url.serialize().to_byte_string().characters(), nullptr, &error);
        g_clear_error(&error);
        reply(launched);
    }
    virtual void capture_request_authorization(WebView::CaptureDevice, IPC::Reply<WebView::CaptureAuthorization> reply) override { reply(WebView::CaptureAuthorization::Authorized); }
    virtual void default_browser_make_default(IPC::Reply<WebView::MakeDefaultBrowserResult> reply) override { reply({ .failed = true, .system_message = {} }); }

    // ^HubClient: extensions
    JsonObject action_state_json(Hub::ExtensionActionState const& state, HashTable<u64>& icons)
    {
        JsonObject object;
        object.set("title"sv, state.title);
        object.set("badge"sv, state.badge_text);
        object.set("enabled"sv, state.enabled);
        if (state.badge_background_color.has_value())
            object.set("background"sv, MUST(String::formatted("{:08x}", state.badge_background_color->value())));
        if (state.badge_text_color.has_value())
            object.set("color"sv, MUST(String::formatted("{:08x}", state.badge_text_color->value())));
        if (!state.icon.has_value() || !state.icon->is_valid())
            return object;
        auto const& bitmap = *state.icon->bitmap();
        // The same few icons come with each change of a badge, so each is only sent once for as long as it is in use.
        u64 id = 14695981039346656037ull;
        auto add = [&](u64 value) { id = (id ^ value) * 1099511628211ull; };
        // Extensions also hand over pixels as a canvas has them.
        bool is_rgba = bitmap.format() == Gfx::BitmapFormat::RGBA8888 || bitmap.format() == Gfx::BitmapFormat::RGBx8888;
        bool is_premultiplied = bitmap.alpha_type() == Gfx::AlphaType::Premultiplied;
        add(bitmap.width());
        add(bitmap.height());
        add(is_rgba * 2 + is_premultiplied);
        for (int y = 0; y < bitmap.height(); ++y) {
            auto const* line = bitmap.scanline(y);
            for (int x = 0; x < bitmap.width(); ++x)
                add(line[x]);
        }
        icons.set(id);
        if (!m_sent_icons.contains(id)) {
            m_sent_icons.set(id);
            Event event(GB_EVENT_EXTENSION_ICON);
            event.id(id).nums(bitmap.width(), bitmap.height(), static_cast<i64>(bitmap.pitch()), is_rgba * 2 + is_premultiplied);
            event.event.data = bitmap.scanline_u8(0);
            event.send();
        }
        object.set("icon"sv, String::number(id));
        return object;
    }
    virtual void extension_actions_changed(Vector<Hub::ExtensionAction> actions, bool) override
    {
        HashTable<u64> icons;
        JsonArray list;
        for (auto const& action : actions) {
            JsonObject object;
            object.set("id"sv, action.extension_id);
            object.set("name"sv, action.display_name);
            object.set("pinned"sv, action.pinned);
            object.set("sidebar"sv, action.is_sidebar);
            object.set("pageAction"sv, action.is_page_action);
            object.set("options"sv, action.has_options_page);
            object.set("private"sv, action.runs_in_private_windows);
            object.set("state"sv, action_state_json(action.state, icons));
            JsonObject tabs;
            for (auto const& tab : action.tabs)
                tabs.set(String::number(tab.tab_id), action_state_json(tab.state, icons));
            object.set("tabs"sv, move(tabs));
            list.must_append(move(object));
        }
        m_sent_icons = move(icons);
        Event(GB_EVENT_EXTENSIONS).s1(list.serialized().to_byte_string()).send();
    }
    virtual void extension_shortcuts_changed(Vector<String> shortcuts, Vector<String> private_shortcuts) override
    {
        auto lines = [](Vector<String> const& list) { return MUST(String::join('\n', list)).to_byte_string(); };
        Event(GB_EVENT_EXTENSION_SHORTCUTS).s1(lines(shortcuts)).s2(lines(private_shortcuts)).send();
    }
    virtual void extension_popup_open(u64 id, u64 owner, String extension, Gfx::IntSize size) override
    {
        Event(GB_EVENT_POPUP_OPEN, owner).id(id).nums(size.width(), size.height()).s1(extension.to_byte_string()).send();
    }
    virtual void extension_popup_resize(u64 id, Gfx::IntSize size) override { Event(GB_EVENT_POPUP_RESIZE, id).nums(size.width(), size.height()).send(); }
    virtual void extension_popup_show(u64 id) override { Event(GB_EVENT_POPUP_SHOW, id).send(); }
    virtual void extension_popup_close(u64 id) override { Event(GB_EVENT_POPUP_CLOSE, id).send(); }
    virtual void extension_sidebar_open(u64 id, u64 window, String extension) override { Event(GB_EVENT_SIDEBAR_OPEN).id(id).nums(static_cast<i64>(window)).s1(extension.to_byte_string()).send(); }
    virtual void extension_sidebar_visibility(u64 id, bool visible) override { Event(GB_EVENT_SIDEBAR_SHOW, id).nums(visible).send(); }
    virtual void extension_sidebar_close(u64 id) override { Event(GB_EVENT_SIDEBAR_CLOSE, id).send(); }
    virtual void extension_install_prompt(Hub::ExtensionInstallPrompt prompt, IPC::Reply<bool> reply) override
    {
        JsonObject texts;
        texts.set("version"sv, prompt.version_line);
        texts.set("intro"sv, prompt.intro);
        texts.set("groups"sv, groups_json(prompt.groups));
        if (prompt.kept_intro.has_value())
            texts.set("keptIntro"sv, *prompt.kept_intro);
        texts.set("keptGroups"sv, groups_json(prompt.kept_groups));
        texts.set("notice"sv, prompt.notice);
        auto question = Questions<bool>::the().add(move(reply), withdraw(GB_EVENT_EXTENSION_PROMPT_CLOSE, 0));
        Event(GB_EVENT_EXTENSION_PROMPT).id(question).nums(1, prompt.is_signed, prompt.is_update).s1(prompt.title.to_byte_string()).s2(texts.serialized().to_byte_string()).send();
    }
    virtual void extension_permission_prompt(Hub::ExtensionPermissionPrompt prompt, IPC::Reply<bool> reply) override
    {
        JsonObject texts;
        texts.set("intro"sv, prompt.intro);
        texts.set("groups"sv, groups_json(prompt.groups));
        auto question = Questions<bool>::the().add(move(reply), withdraw(GB_EVENT_EXTENSION_PROMPT_CLOSE, 0));
        Event(GB_EVENT_EXTENSION_PROMPT).id(question).nums(0, 1).s1(prompt.title.to_byte_string()).s2(texts.serialized().to_byte_string()).send();
    }
    virtual void extension_notice(String title, String text) override { Event(GB_EVENT_EXTENSION_NOTICE).s1(title.to_byte_string()).s2(text.to_byte_string()).send(); }
    virtual void choose_extension_to_install() override { Event(GB_EVENT_CHOOSE_EXTENSION).send(); }
    virtual void window_request(WebView::WindowRequest request, IPC::Reply<Optional<String>, Optional<u64>> reply) override
    {
        using Kind = WebView::WindowRequest::Kind;
        auto name = [&] {
            switch (request.kind) {
            case Kind::MoveTabs: return "move"sv;
            case Kind::ActivateTab: return "activate"sv;
            case Kind::SetTabPinned: return "pin"sv;
            case Kind::OpenWindow: return "open"sv;
            case Kind::ChangeWindow: return "change"sv;
            case Kind::RemoveWindow: return "remove"sv;
            case Kind::RemoveTab: return "close"sv;
            }
            // A newer engine may want more, which the interface declines.
            return ""sv;
        }();
        JsonObject object;
        JsonArray moves, urls;
        for (auto const& move_ : request.moves) {
            JsonObject entry;
            entry.set("view"sv, move_.view_id);
            entry.set("window"sv, move_.window_key);
            entry.set("index"sv, move_.index);
            moves.must_append(move(entry));
        }
        for (auto const& url : request.urls)
            urls.must_append(url.serialize());
        object.set("kind"sv, name);
        object.set("moves"sv, move(moves));
        object.set("urls"sv, move(urls));
        object.set("view"sv, request.view_id.value_or(0));
        object.set("window"sv, request.window_key);
        object.set("pinned"sv, request.pinned);
        object.set("focused"sv, request.focused.value_or(request.kind == Kind::OpenWindow));
        if (request.state.has_value())
            object.set("state"sv, to_underlying(*request.state));
        object.set("width"sv, request.width.value_or(0));
        object.set("height"sv, request.height.value_or(0));
        object.set("private"sv, request.is_private);
        Event(GB_EVENT_WINDOW_REQUEST).id(Questions<Optional<String>, Optional<u64>>::the().add(move(reply))).s1(object.serialized().to_byte_string()).send();
    }

    // ^HubClient: downloads
    void report_download(Hub::DownloadState const& download)
    {
        Event event(GB_EVENT_DOWNLOAD);
        event.id(download.id)
            .nums(to_underlying(download.status), static_cast<i64>(download.downloaded_size), download.total_size.has_value() ? static_cast<i64>(*download.total_size) : -1, download.is_private == WebView::IsPrivate::Yes)
            .s1(download.url.serialize().to_byte_string())
            .s2(download.destination);
        if (download.error.has_value())
            event.s3(download.error->to_byte_string());
        event.send();
    }
    virtual void download_added(Hub::DownloadState download) override { report_download(download); }
    virtual void download_updated(Hub::DownloadState download) override { report_download(download); }
    virtual void download_removed(u64 id, WebView::IsPrivate) override { Event(GB_EVENT_DOWNLOAD_REMOVED).id(id).send(); }
    virtual void app_ask_user_for_download_path(ByteString file, IPC::Reply<Optional<ByteString>> reply) override
    {
        Event(GB_EVENT_DOWNLOAD_PATH).id(Questions<Optional<ByteString>>::the().add(move(reply))).s1(move(file)).send();
    }

    // ^HubClient: the application
    virtual void app_set_clipboard_text(String text, WebView::Application::ClipboardType type) override
    {
        Event(GB_EVENT_SET_CLIPBOARD).nums(type == WebView::Application::ClipboardType::Selection).s1(text.to_byte_string()).send();
    }
    virtual void app_insert_clipboard_item(Web::Clipboard::SystemClipboardItem item) override
    {
        auto& parts = item.system_clipboard_representations;
        for (size_t i = 0; i < parts.size(); ++i) {
            auto const* bytes = parts[i].data.get_pointer<ByteString>();
            Event event(GB_EVENT_SET_CLIPBOARD_ITEM);
            event.s1(parts[i].name.to_byte_string()).nums(bytes ? static_cast<i64>(bytes->length()) : 0, i == 0, i + 1 == parts.size());
            event.event.data = bytes ? reinterpret_cast<u8 const*>(bytes->characters()) : nullptr;
            event.send();
        }
    }
    virtual void app_read_clipboard_text(WebView::Application::ClipboardType type, IPC::Reply<Utf16String> reply) override
    {
        Event(GB_EVENT_READ_CLIPBOARD).id(Questions<Utf16String>::the().add(move(reply))).nums(type == WebView::Application::ClipboardType::Selection, 0).send();
    }
    virtual void app_read_clipboard_item(IPC::Reply<Web::Clipboard::SystemClipboardItem> reply) override
    {
        Event(GB_EVENT_READ_CLIPBOARD).id(Questions<Web::Clipboard::SystemClipboardItem>::the().add(move(reply))).nums(0, 1).send();
    }
    virtual void app_display_download_confirmation_dialog(String name, ByteString path) override { Event(GB_EVENT_SAVED).s1(name.to_byte_string()).s2(path).send(); }
    virtual void app_display_error_dialog(String message) override { Event(GB_EVENT_ERROR).s1(message.to_byte_string()).send(); }
    virtual void app_quit_for_signal() override { Event(GB_EVENT_QUIT).send(); }
    virtual void settings_changed(ByteString json, u64 last_change) override
    {
        settings_json = move(json);
        Event(GB_EVENT_SETTINGS).id(last_change).s1(settings_json).send();
    }
    virtual void notification_show(u64 id, u64, Optional<u64>, Web::NotificationsAPI::NotificationData data, String, Optional<Gfx::ShareableBitmap>) override
    {
        Event(GB_EVENT_NOTIFICATION).id(id).s1(narrow(data.title)).s2(narrow(data.body)).send();
    }
    virtual void notification_close(u64 id) override { Event(GB_EVENT_NOTIFICATION_CLOSE).id(id).send(); }

private:
    HashTable<u64> m_sent_icons;
    RefPtr<Gfx::Bitmap const> m_art;
    OwnPtr<Core::GeolocationProvider> m_location;
    OwnPtr<WebView::GamepadSource> m_gamepads;
    HashMap<u64, Core::GeolocationProvider::RequestId> m_location_requests;
    HashMap<u64, Core::GeolocationProvider::WatchId> m_location_watches;
};

ByteString s_proxy;

// The engine takes its proxy from the environment, and only when it starts.
Vector<ByteString> environment_with_proxy()
{
    Vector<ByteString> environment;
    for (auto** entry = environ; *entry; ++entry) {
        ByteString variable { *entry };
        auto name = variable.view().substring_view(0, variable.find('=').value_or(variable.length()));
        if (!name.ends_with("_proxy"sv, CaseSensitivity::CaseInsensitive))
            environment.append(move(variable));
    }
    environment.append(ByteString::formatted("all_proxy={}", s_proxy));
    environment.append("no_proxy=localhost,127.0.0.1,::1"sv);
    return environment;
}

ErrorOr<int> start(char const* profile_path)
{
    IPC::MessageBuffer buffer;
    IPC::Encoder encoder { buffer };
    TRY(encoder.encode(ui_info()));

    Vector<ByteString> arguments;
    arguments.append(ByteString::formatted("--profile-path={}", profile_path));
    if (auto const* extra = getenv("GLOBE_ENGINE_ARGS")) {
        for (auto part : StringView { extra, strlen(extra) }.split_view(' '))
            arguments.append(part);
    }
    arguments.append(ByteString::formatted("--ui-info={}", encode_hex(buffer.data().span())));
    arguments.append(ByteString::formatted("--ui-pid={}", getpid()));

    auto sockets = TRY(Core::System::socketpair(AF_LOCAL, SOCK_STREAM | SOCK_CLOEXEC, 0));
    Core::ProcessSpawnOptions options {
        .name = "ladybird-hub"sv,
        .executable = ByteString::formatted("{}/libexec/ladybird-hub", s_engine_root),
        .arguments = arguments,
    };
    if (!s_proxy.is_empty())
        options.environment = environment_with_proxy();
    options.inherited_handles.append({ "ipc"sv, sockets[1] });
    auto process = TRY(Core::Process::spawn(options));
    sockets[1].close();

    s_connection = adopt_ref(*new Connection(TRY(IPC::Transport::adopt_socket(move(sockets[0])))));
    s_hub = s_connection.ptr();
    auto state = s_hub->try_initialize();
    if (state.is_error()) {
        s_hub = nullptr;
        s_connection = nullptr;
        auto status = TRY(process.wait_for_termination());
        warnln("Globe: the engine ended with status {}", status);
        return status == 0 ? 1 : -1;
    }
    auto initial = state.release_value();
    s_hub->initialized = true;
    s_hub->settings_json = move(initial.settings_json);
    s_hub->downloads = move(initial.downloads);
    return 0;
}

Web::UIEvents::KeyCode key_code(u32 keyval)
{
    using enum Web::UIEvents::KeyCode;
    switch (keyval) {
    case GDK_KEY_BackSpace: return Key_Backspace;
    case GDK_KEY_Tab: case GDK_KEY_ISO_Left_Tab: case GDK_KEY_KP_Tab: return Key_Tab;
    case GDK_KEY_Return: case GDK_KEY_KP_Enter: case GDK_KEY_ISO_Enter: return Key_Return;
    case GDK_KEY_Escape: return Key_Escape;
    case GDK_KEY_Delete: case GDK_KEY_KP_Delete: return Key_Delete;
    case GDK_KEY_Insert: case GDK_KEY_KP_Insert: return Key_Insert;
    case GDK_KEY_Home: case GDK_KEY_KP_Home: return Key_Home;
    case GDK_KEY_End: case GDK_KEY_KP_End: return Key_End;
    case GDK_KEY_Page_Up: case GDK_KEY_KP_Page_Up: return Key_PageUp;
    case GDK_KEY_Page_Down: case GDK_KEY_KP_Page_Down: return Key_PageDown;
    case GDK_KEY_Left: case GDK_KEY_KP_Left: return Key_Left;
    case GDK_KEY_Right: case GDK_KEY_KP_Right: return Key_Right;
    case GDK_KEY_Up: case GDK_KEY_KP_Up: return Key_Up;
    case GDK_KEY_Down: case GDK_KEY_KP_Down: return Key_Down;
    case GDK_KEY_Shift_L: return Key_LeftShift;
    case GDK_KEY_Shift_R: return Key_RightShift;
    case GDK_KEY_Control_L: return Key_LeftControl;
    case GDK_KEY_Control_R: return Key_RightControl;
    case GDK_KEY_Alt_L: return Key_LeftAlt;
    case GDK_KEY_Alt_R: return Key_RightAlt;
    case GDK_KEY_ISO_Level3_Shift: return Key_AltGr;
    case GDK_KEY_Super_L: return Key_LeftSuper;
    case GDK_KEY_Super_R: return Key_RightSuper;
    case GDK_KEY_Caps_Lock: return Key_CapsLock;
    case GDK_KEY_Num_Lock: return Key_NumLock;
    case GDK_KEY_Scroll_Lock: return Key_ScrollLock;
    case GDK_KEY_Pause: return Key_PauseBreak;
    case GDK_KEY_Print: return Key_PrintScreen;
    case GDK_KEY_Menu: return Key_Menu;
    default: break;
    }
    if (keyval >= GDK_KEY_F1 && keyval <= GDK_KEY_F12)
        return static_cast<Web::UIEvents::KeyCode>(Key_F1 + (keyval - GDK_KEY_F1));
    if (auto code_point = gdk_keyval_to_unicode(keyval))
        return Web::UIEvents::code_point_to_key_code(code_point);
    return Key_Invalid;
}

Web::UIEvents::KeyModifier key_modifiers(u32 modifiers) { return static_cast<Web::UIEvents::KeyModifier>(modifiers & 0xf); }

}

int gb_init(char const* engine_root, char const* profile_path, bool dark, GbEventCallback on_event, GbFrameCallback on_frame)
{
    s_on_event = on_event;
    s_on_frame = on_frame;
    s_engine_root = str(engine_root);
    s_dark = s_websites_dark = dark;
    signal(SIGPIPE, SIG_IGN);
    Core::EventLoopManager::install(*new GLibEventLoopManager);
    (void)Core::EventLoop::initialize_for_current_thread();
    WebView::GeolocationProviderPortal::install();
    auto result = start(profile_path);
    if (result.is_error()) {
        warnln("Globe: cannot start the engine: {}", result.error());
        return -1;
    }
    return result.value();
}

void gb_shutdown()
{
    if (!s_connection)
        return;
    s_connection->initialized = false;
    views().clear();
    s_connection->transport().close();
    s_hub = nullptr;
    s_connection = nullptr;
}

// After the engine has died, there still are windows to use until Globe restarts.
#define HUB_OR_RETURN(...)            \
    if (!s_hub || !s_hub->is_open()) \
    return __VA_ARGS__

void gb_ui_started()
{
    HUB_OR_RETURN();
    s_hub->async_ui_did_start();
    for (auto const& download : exchange(s_hub->downloads, {}))
        s_hub->report_download(download);
}
void gb_set_mobile(bool mobile)
{
    HUB_OR_RETURN();
    ByteString agent = Web::default_user_agent;
    // What browsers on phones say, which is what websites look for.
    if (mobile)
        agent = agent.replace("X11; Linux x86_64"sv, "Linux; Android 10; K"sv, ReplaceMode::FirstOnly).replace(" Safari/"sv, " Mobile Safari/"sv, ReplaceMode::FirstOnly);
    s_hub->async_set_user_agent_string(MUST(String::from_byte_string(agent)));
}
void gb_set_proxy(char const* address) { s_proxy = { address, strlen(address) }; }
void gb_set_screen(int32_t width, int32_t height) { s_screen = { width, height }; }
void gb_set_theme(bool interface_dark, bool websites_dark, uint32_t accent)
{
    s_accent = Gfx::Color::from_bgrx(accent);
    s_dark = interface_dark;
    s_websites_dark = websites_dark;
    HUB_OR_RETURN();
    s_hub->async_ui_info_changed(ui_info());
    auto theme = system_theme();
    for (auto const& [id, view] : views()) {
        s_hub->async_view_set_page_background_color_to_system_canvas(id, websites_dark);
        s_hub->async_view_set_system_theme(id, theme);
        s_hub->async_view_update_interface_color_scheme(id);
    }
}
void gb_set_accept_dmabuf(bool accept)
{
    s_accept_dmabuf = accept;
    HUB_OR_RETURN();
    for (auto const& [id, view] : views())
        s_hub->async_view_set_presents_from_cpu_memory(id, !accept);
}
void gb_set_dmabuf_modifiers(uint64_t const* modifiers, size_t count)
{
    dmabuf_modifiers().clear();
    for (size_t i = 0; i < count; ++i)
        dmabuf_modifiers().append(modifiers[i]);
}
uint64_t gb_update_settings(char const* json)
{
    HUB_OR_RETURN(0);
    auto change = s_hub->next_settings_change++;
    s_hub->async_update_settings(change, str(json));
    return change;
}
char* gb_settings_json() { return strdup(s_hub ? s_hub->settings_json.characters() : "{}"); }
void gb_string_free(char* text) { free(text); }

char* gb_url_from_input(char const* text)
{
    auto url = WebView::sanitize_url(StringView { text, strlen(text) });
    return url.has_value() ? strdup(url->serialize().to_byte_string().characters()) : nullptr;
}
char* gb_url_for_display(char const* text)
{
    auto url = parse(text);
    return strdup(url.has_value() ? WebView::url_for_display(*url).to_byte_string().characters() : text);
}

char* gb_registrable_domain(char const* text)
{
    auto url = parse(text);
    if (!url.has_value() || !url->host().has_value())
        return nullptr;
    auto domain = url->host()->registrable_domain();
    return domain.has_value() ? strdup(domain->to_byte_string().characters()) : nullptr;
}

uint64_t gb_view_new(bool is_private, double scale, uint64_t page_host)
{
    HUB_OR_RETURN(0);
    return s_hub->open_view(is_private, scale, page_host ? Optional<u64> { page_host } : Optional<u64> {});
}
void gb_reset_private_session()
{
    HUB_OR_RETURN();
    s_hub->async_reset_private_browsing_session();
}
void gb_view_destroy(uint64_t id)
{
    HUB_OR_RETURN();
    if (views().remove(id))
        s_hub->async_destroy_view(id);
}
uint64_t gb_view_discard(uint64_t id)
{
    HUB_OR_RETURN(0);
    auto* view = find(id);
    if (!view)
        return 0;
    auto answer = s_hub->try_view_keep_state_for_discarding(id, view->discard_generation);
    if (answer.is_error() || !answer.value().has_value())
        return 0;
    auto kept = *answer.value();
    auto history = s_hub->try_view_session_history_snapshot(id);
    if (history.is_error())
        return 0;
    discarded_histories().set(kept, history.release_value());
    return kept;
}
void gb_view_keep(uint64_t id)
{
    HUB_OR_RETURN();
    if (auto* view = find(id))
        s_hub->async_view_decline_discard(id, view->discard_generation);
}
bool gb_view_restore(uint64_t id, uint64_t discarded)
{
    HUB_OR_RETURN(false);
    auto history = discarded_histories().take(discarded);
    if (!history.has_value())
        return false;
    s_hub->async_view_restore_state_of_discarded_tab(id, discarded);
    if (!history->has_value())
        return false;
    auto restored = s_hub->try_view_restore_session_history_from_snapshot(id, history->release_value());
    return !restored.is_error() && restored.value();
}
void gb_forget_discarded(uint64_t discarded)
{
    if (!discarded_histories().remove(discarded))
        return;
    HUB_OR_RETURN();
    s_hub->async_forget_state_of_discarded_tab(discarded);
}
void gb_view_refresh(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->report_state(id);
}
void gb_view_load(uint64_t id, char const* text)
{
    HUB_OR_RETURN();
    if (auto url = parse(text); url.has_value())
        s_hub->async_view_load(id, *url, Web::Bindings::NavigationHistoryBehavior::Auto);
}
void gb_view_reload(uint64_t id, bool bypass)
{
    HUB_OR_RETURN();
    s_hub->async_view_reload(id, bypass ? WebView::BypassCache::Yes : WebView::BypassCache::No);
}
void gb_view_stop(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_view_stop_loading(id);
}
void gb_view_go(uint64_t id, int32_t delta)
{
    HUB_OR_RETURN();
    s_hub->async_view_traverse_the_history_by_delta(id, delta);
}
void gb_view_set_viewport(uint64_t id, int32_t width, int32_t height, double scale)
{
    HUB_OR_RETURN();
    if (auto* view = find(id))
        view->scale = scale;
    s_hub->async_view_set_viewport(id, { width, height }, scale);
    s_hub->async_view_set_window_size(id, { static_cast<int>(width / scale), static_cast<int>(height / scale) });
}
void gb_view_set_frame_rate(uint64_t id, uint64_t window, double frames_per_second)
{
    HUB_OR_RETURN();
    s_hub->async_view_set_display_metadata(id, window, frames_per_second, {});
}
void gb_set_paint_time(uint64_t window, int64_t time, int64_t interval)
{
    HUB_OR_RETURN();
    s_hub->async_did_refresh_display(window, MonotonicTime {} + AK::Duration::from_microseconds(time), AK::Duration::from_microseconds(interval));
}
void gb_view_set_visible(uint64_t id, bool visible)
{
    HUB_OR_RETURN();
    if (auto* view = find(id))
        view->visible = visible;
    s_hub->async_view_set_system_visibility_state(id, visible ? Web::HTML::VisibilityState::Visible : Web::HTML::VisibilityState::Hidden);
    s_hub->async_view_set_current_tab_of_window(id, visible);
}
void gb_view_set_awake(uint64_t id, bool awake)
{
    HUB_OR_RETURN();
    s_hub->async_view_set_system_visibility_state(id, awake ? Web::HTML::VisibilityState::Visible : Web::HTML::VisibilityState::Hidden);
}
void gb_view_set_focus(uint64_t id, bool focused)
{
    HUB_OR_RETURN();
    s_hub->async_view_set_has_system_focus(id, focused);
}
void gb_view_set_fullscreen(uint64_t id, bool on)
{
    HUB_OR_RETURN();
    s_hub->async_view_set_is_fullscreen(id, on ? Web::ViewportIsFullscreen::Yes : Web::ViewportIsFullscreen::No);
}
void gb_view_exit_fullscreen(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_view_exit_fullscreen(id);
}
void gb_view_zoom(uint64_t id, int32_t direction)
{
    HUB_OR_RETURN();
    if (direction > 0)
        s_hub->async_view_zoom_in(id);
    else if (direction < 0)
        s_hub->async_view_zoom_out(id);
    else
        s_hub->async_view_reset_zoom(id);
}
void gb_view_toggle_mute(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_view_toggle_page_mute_state(id);
}
void gb_view_request_close(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_view_request_close(id);
}
void gb_active_view_changed(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_active_view_changed(id ? Optional<u64> { id } : Optional<u64> {});
}

void gb_view_edit(uint64_t id, GbEdit edit)
{
    HUB_OR_RETURN();
    switch (edit) {
    case GB_EDIT_UNDO: return s_hub->async_view_undo(id);
    case GB_EDIT_REDO: return s_hub->async_view_redo(id);
    case GB_EDIT_CUT: return s_hub->async_view_cut_selection(id);
    case GB_EDIT_COPY: return s_hub->async_view_copy_selection(id);
    case GB_EDIT_PASTE: return s_hub->async_view_paste(id, Web::Clipboard::PasteMode::AllMimeTypes);
    case GB_EDIT_PASTE_PLAIN: return s_hub->async_view_paste(id, Web::Clipboard::PasteMode::PlainTextOnly);
    case GB_EDIT_SELECT_ALL: return s_hub->async_view_select_all(id);
    case GB_EDIT_COPY_IMAGE: return s_hub->async_view_copy_context_menu_image(id);
    case GB_EDIT_INSPECT: return s_hub->async_view_inspect_context_menu_element(id);
    case GB_EDIT_VIEW_SOURCE: return s_hub->async_view_get_source(id);
    case GB_EDIT_SCREENSHOT: return s_hub->async_view_take_and_save_screenshot(id, WebView::ViewImplementation::ScreenshotType::Full);
    case GB_EDIT_SCREENSHOT_VISIBLE: return s_hub->async_view_take_and_save_screenshot(id, WebView::ViewImplementation::ScreenshotType::Visible);
    }
}
void gb_view_take_snapshot(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_view_take_frame_snapshot(id, [id](IPC::ReplyOr<Optional<Gfx::ShareableBitmap>> reply) {
        Event event(GB_EVENT_SNAPSHOT, id);
        if (reply.is_error() || !reply.value().has_value() || !reply.value()->is_valid())
            return event.send();
        auto const& bitmap = *reply.value()->bitmap();
        event.nums(bitmap.width(), bitmap.height(), static_cast<i64>(bitmap.pitch()));
        event.event.data = bitmap.scanline_u8(0);
        event.send();
    });
}
void gb_view_save_picture(uint64_t id, uint8_t const* pixels, int32_t width, int32_t height, size_t stride)
{
    HUB_OR_RETURN();
    auto bitmap = Gfx::Bitmap::create_shareable(Gfx::BitmapFormat::BGRA8888, Gfx::AlphaType::Unpremultiplied, { width, height });
    if (bitmap.is_error())
        return;
    for (int y = 0; y < height; ++y) {
        auto* line = bitmap.value()->scanline(y);
        memcpy(line, pixels + y * stride, width * sizeof(u32));
        // Pages are opaque, whatever their pixels say.
        for (int x = 0; x < width; ++x)
            line[x] |= 0xff000000;
    }
    s_hub->async_view_save_screenshot(id, bitmap.value()->to_shareable_bitmap());
}
static void follow_from_menu(u64 id, WebView::ContextMenuNavigationTarget target, GbFollow how)
{
    HUB_OR_RETURN();
    auto* view = find(id);
    if (!view)
        return;
    using enum WebView::ContextMenuNavigationAction;
    static constexpr WebView::ContextMenuNavigationAction actions[] = { Open, OpenInNewTab, OpenInNewWindow, OpenInPrivateWindow, SaveAs };
    // The engine opens no window that is not private for a page that is.
    auto action = how == GB_FOLLOW_NEW_WINDOW && view->is_private ? OpenInPrivateWindow : actions[how];
    s_hub->async_view_do_context_menu_navigation_action(id, view->menu, target, action);
}
void gb_view_follow_menu_link(uint64_t id, GbFollow how) { follow_from_menu(id, WebView::ContextMenuNavigationTarget::Link, how); }
void gb_view_follow_menu_media(uint64_t id, GbFollow how) { follow_from_menu(id, WebView::ContextMenuNavigationTarget::Resource, how); }
void gb_view_menu_media(uint64_t id, GbMedia what)
{
    HUB_OR_RETURN();
    using Action = WebView::ContextMenuMediaAction;
    static constexpr Action actions[] = { Action::TogglePlay, Action::ToggleMute, Action::ToggleControls, Action::ToggleLoop, Action::ToggleFullscreen, Action::TogglePictureInPicture };
    s_hub->async_view_do_context_menu_media_action(id, actions[what]);
}
void gb_view_menu_media_speed(uint64_t id, double speed)
{
    HUB_OR_RETURN();
    s_hub->async_view_set_context_menu_media_playback_rate(id, speed);
}
void gb_view_find(uint64_t id, char const* text, bool match_case)
{
    HUB_OR_RETURN();
    s_hub->async_view_find_in_page(id, utf16(text), match_case ? CaseSensitivity::CaseSensitive : CaseSensitivity::CaseInsensitive);
}
void gb_view_find_step(uint64_t id, int32_t direction)
{
    HUB_OR_RETURN();
    if (direction < 0)
        s_hub->async_view_find_in_page_previous_match(id);
    else
        s_hub->async_view_find_in_page_next_match(id);
}
void gb_view_find_end(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_view_find_in_page_end(id);
}

static u64 s_next_input_id = 1ull << 32;

void gb_view_mouse(uint64_t id, int32_t type, double x, double y, uint32_t button, uint32_t buttons, uint32_t modifiers, int32_t clicks)
{
    HUB_OR_RETURN();
    static constexpr Web::MouseEvent::Type types[] = { Web::MouseEvent::Type::MouseDown, Web::MouseEvent::Type::MouseUp, Web::MouseEvent::Type::MouseMove, Web::MouseEvent::Type::MouseLeave, Web::MouseEvent::Type::MouseCancel };
    Web::MouseEvent event {};
    event.type = types[clamp(type, 0, 4)];
    if (auto* view = find(id); view && view->has_pointer) {
        // It does not go anywhere, whatever GTK says.
        if (event.type == Web::MouseEvent::Type::MouseMove || event.type == Web::MouseEvent::Type::MouseLeave)
            return;
        event.locked_pointer_movement = Gfx::FloatPoint {};
    }
    event.position = { static_cast<int>(x), static_cast<int>(y) };
    event.screen_position = event.position;
    event.button = static_cast<Web::UIEvents::MouseButton>(button);
    event.buttons = static_cast<Web::UIEvents::MouseButton>(buttons);
    event.modifiers = key_modifiers(modifiers);
    event.click_count = clicks;
    s_hub->async_view_enqueue_mouse_event(id, s_next_input_id++, event);
}
void gb_view_mouse_by(uint64_t id, double x, double y, double dx, double dy, uint32_t buttons, uint32_t modifiers)
{
    HUB_OR_RETURN();
    Web::MouseEvent event {};
    event.type = Web::MouseEvent::Type::MouseMove;
    event.position = { static_cast<int>(x), static_cast<int>(y) };
    event.screen_position = event.position;
    event.buttons = static_cast<Web::UIEvents::MouseButton>(buttons);
    event.modifiers = key_modifiers(modifiers);
    event.locked_pointer_movement = Gfx::FloatPoint { static_cast<float>(dx), static_cast<float>(dy) };
    s_hub->async_view_enqueue_mouse_event(id, s_next_input_id++, event);
}
void gb_view_has_pointer(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_view_did_capture_pointer(id);
}
void gb_view_exit_pointer_lock(uint64_t id)
{
    HUB_OR_RETURN();
    // The mouse is free at once, and the page hears of it later.
    if (auto* view = find(id))
        view->has_pointer = false;
    s_hub->async_view_exit_pointer_lock(id);
}
void gb_view_scroll(uint64_t id, double x, double y, double dx, double dy, bool precise, int32_t phase, uint32_t modifiers)
{
    HUB_OR_RETURN();
    Web::MouseEvent event {};
    event.type = Web::MouseEvent::Type::MouseWheel;
    event.position = { static_cast<int>(x), static_cast<int>(y) };
    event.screen_position = event.position;
    event.modifiers = key_modifiers(modifiers);
    event.wheel_delta_x = dx;
    event.wheel_delta_y = dy;
    event.wheel_delta_precision = precise ? Web::WheelDeltaPrecision::Precise : Web::WheelDeltaPrecision::Discrete;
    event.wheel_tick_120ths_x = Web::wheel_tick_120ths_from_pixel_delta(dx, event.wheel_delta_precision);
    event.wheel_tick_120ths_y = Web::wheel_tick_120ths_from_pixel_delta(dy, event.wheel_delta_precision);
    event.scroll_gesture_phase = static_cast<Web::ScrollGesturePhase>(phase);
    if (auto* view = find(id); view && view->has_pointer)
        event.locked_pointer_movement = Gfx::FloatPoint {};
    s_hub->async_view_enqueue_mouse_event(id, s_next_input_id++, event);
}
uint64_t gb_view_drag(uint64_t id, int32_t type, double x, double y, uint32_t modifiers, char const* paths)
{
    HUB_OR_RETURN(0);
    using enum Web::DragEvent::Type;
    static constexpr Web::DragEvent::Type types[] = { DragStart, DragMove, DragEnd, Drop };
    Web::DragEvent event {};
    event.type = types[type & 3];
    if (event.type != DragEnd) {
        event.position = { static_cast<int>(x), static_cast<int>(y) };
        event.screen_position = event.position;
        event.button = Web::UIEvents::MouseButton::Primary;
        event.buttons = Web::UIEvents::MouseButton::Primary;
        event.modifiers = key_modifiers(modifiers);
    }
    if (event.type == DragStart) {
        auto list = str(paths);
        for (auto path : list.view().split_view('\n')) {
            // They are all in one message, which only holds so many.
            if (event.files.size() == IPC::MAX_MESSAGE_FD_COUNT)
                break;
            if (auto file = WebView::create_selected_file(path); !file.is_error())
                event.files.append(file.release_value());
        }
    }
    auto input = s_next_input_id++;
    s_hub->async_view_enqueue_drag_event(id, input, move(event));
    return input;
}
void gb_view_correct(uint64_t id, int32_t what, char const* text)
{
    HUB_OR_RETURN();
    auto word = Utf16String::from_utf8(StringView { text, strlen(text) });
    if (what == 0)
        s_hub->async_view_replace_context_menu_misspelling(id, word);
    else if (what == 1)
        s_hub->async_view_ignore_misspelling(id, word);
    else
        s_hub->async_view_learn_misspelling(id, word);
}
void gb_set_spelling(bool on) { Spelling::the().enabled = on; }
void gb_media_action(int32_t action, double value)
{
    HUB_OR_RETURN();
    using Action = Web::Bindings::MediaSessionAction;
    auto what = static_cast<Action>(action);
    Optional<double> offset, time;
    if (what == Action::Seekto)
        time = value;
    else if ((what == Action::Seekbackward || what == Action::Seekforward) && value > 0)
        offset = value;
    s_hub->async_media_session_action(what, offset, time, {});
}
void gb_view_pinch(uint64_t id, double x, double y, double scale_delta, bool continues)
{
    HUB_OR_RETURN();
    Web::PinchEvent event {};
    event.position = { static_cast<int>(x), static_cast<int>(y) };
    event.scale_delta = scale_delta;
    event.continues_gesture = continues;
    s_hub->async_view_enqueue_pinch_event(id, event);
}
void gb_view_key(uint64_t id, uint64_t input_id, bool down, uint32_t keyval, uint32_t keycode, uint32_t unmodified, uint32_t modifiers, bool repeat)
{
    HUB_OR_RETURN();
    Web::KeyEvent event {};
    event.type = down ? Web::KeyEvent::Type::KeyDown : Web::KeyEvent::Type::KeyUp;
    event.key = key_code(keyval);
    event.modifiers = key_modifiers(modifiers);
    event.code_point = event.key == Web::UIEvents::Key_Return ? '\n' : gdk_keyval_to_unicode(keyval);
    event.repeat = repeat;
    event.should_insert_text = down && event.code_point != 0 && !(modifiers & 0b1010) && event.key != Web::UIEvents::Key_Tab;
    if (keycode >= 8)
        event.physical_key = Web::UIEvents::physical_key_from_scan_code(keycode - 8);
    event.unmodified_key = key_code(unmodified);
    s_hub->async_view_enqueue_key_event(id, input_id, event);
}
void gb_view_ime_commit(uint64_t id, char const* text)
{
    HUB_OR_RETURN();
    s_hub->async_view_commit_text_from_input_method(id, utf16(text), 0, 0);
}
void gb_view_ime_preedit(uint64_t id, char const* text)
{
    HUB_OR_RETURN();
    s_hub->async_view_set_marked_text_from_input_method(id, utf16(text));
}

void gb_answer_alert(uint64_t id)
{
    Questions<>::the().answer(id);
}
void gb_answer_prompt(uint64_t id, char const* text)
{
    Questions<Optional<Utf16String>>::the().answer(id, text ? Optional<Utf16String> { utf16(text) } : Optional<Utf16String> {});
}
void gb_answer_yes_no(uint64_t id, bool yes)
{
    Questions<bool>::the().answer(id, yes);
}
void gb_answer_permission(uint64_t id, int32_t outcome)
{
    Questions<Web::Permissions::PromptOutcome>::the().answer(id, static_cast<Web::Permissions::PromptOutcome>(outcome));
}
void gb_answer_auth(uint64_t id, char const* user, char const* password)
{
    Questions<Optional<Utf16String>, Utf16String>::the().answer(id, user ? Optional<Utf16String> { utf16(user) } : Optional<Utf16String> {}, utf16(password));
}
void gb_answer_files(uint64_t id, char const* const* paths, size_t count)
{
    Vector<Web::HTML::SelectedFile> files;
    for (size_t i = 0; i < count; ++i) {
        auto file = WebView::create_selected_file(str(paths[i]));
        if (file.is_error())
            warnln("Globe: cannot open {}: {}", paths[i], file.error());
        else
            files.append(file.release_value());
    }
    Questions<Vector<Web::HTML::SelectedFile>>::the().answer(id, files);
}
void gb_answer_color(uint64_t id, uint64_t picker, bool picked, uint32_t argb)
{
    HUB_OR_RETURN();
    s_hub->async_view_color_picker_update(id, picker, picked ? Optional<Color> { Color::from_bgra(argb) } : Optional<Color> {}, Web::HTML::ColorPickerUpdateState::Closed);
}
void gb_answer_select(uint64_t id, uint64_t shown, int64_t item)
{
    // A list that was replaced closes too, which is no answer.
    auto current = choices().get(id);
    if (!current.has_value() || current->shown != shown)
        return;
    choices().remove(id);
    Questions<Optional<u32>>::the().answer(current->question, item < 0 ? Optional<u32> {} : Optional<u32> { static_cast<u32>(item) });
}
void gb_answer_download_path(uint64_t id, char const* path)
{
    Questions<Optional<ByteString>>::the().answer(id, path ? Optional<ByteString> { str(path) } : Optional<ByteString> {});
}
void gb_answer_passkey_choice(uint64_t id, int64_t index)
{
    Questions<Optional<u32>>::the().answer(id, index < 0 ? Optional<u32> {} : Optional<u32> { static_cast<u32>(index) });
}
void gb_answer_pin(uint64_t id, char const* pin)
{
    Questions<Optional<String>>::the().answer(id, pin ? Optional<String> { utf8(pin) } : Optional<String> {});
}
void gb_answer_places(uint64_t id, GbPlaces what, char const* text, uint64_t number)
{
    switch (what) {
    case GB_PLACES_IDLE_TIME: return Questions<u64>::the().answer(id, number);
    case GB_PLACES_BOOKMARKS:
    case GB_PLACES_CLOSED_TABS: return Questions<String>::the().answer(id, utf8(text));
    case GB_PLACES_RESTORE_TAB: return Questions<Optional<String>, u64>::the().answer(id, text ? Optional<String> { utf8(text) } : Optional<String> {}, number);
    case GB_PLACES_HISTORY: break;
    }
    Vector<WebView::ExtensionHistoryPage> pages;
    if (auto list = JsonValue::from_string(utf8(text)); !list.is_error() && list.value().is_array()) {
        list.value().as_array().for_each([&](JsonValue const& value) {
            auto const& page = value.as_object();
            pages.append(WebView::ExtensionHistoryPage { .url = page.get_string("url"sv).value_or({}), .title = page.get_string("title"sv).map([](auto const& title) { return String { title }; }), .visit_count = page.get_i64("visits"sv).value_or(0), .last_visit_time = UnixDateTime::from_milliseconds_since_epoch(page.get_i64("time"sv).value_or(0)) });
        });
    }
    Questions<Vector<WebView::ExtensionHistoryPage>>::the().answer(id, pages);
}
void gb_answer_clipboard_text(uint64_t id, char const* text)
{
    Questions<Utf16String>::the().answer(id, utf16(text));
}
void gb_answer_clipboard_item(uint64_t id, char const* const* types, uint8_t const* const* data, size_t const* sizes, size_t count)
{
    Web::Clipboard::SystemClipboardItem item;
    for (size_t i = 0; i < count; ++i)
        item.system_clipboard_representations.append({ utf8(types[i]), ByteString { reinterpret_cast<char const*>(data[i]), sizes[i] } });
    Questions<Web::Clipboard::SystemClipboardItem>::the().answer(id, item);
}
void gb_notification_result(uint64_t id, int32_t what)
{
    HUB_OR_RETURN();
    if (what == 0)
        s_hub->async_notification_shown(id);
    else if (what == 1)
        s_hub->async_notification_clicked(id);
    else
        s_hub->async_notification_closed(id, true);
}
void gb_download_control(uint64_t id, int32_t what)
{
    HUB_OR_RETURN();
    switch (what) {
    case GB_DOWNLOAD_CANCEL: return s_hub->async_cancel_download(id);
    case GB_DOWNLOAD_PAUSE: return s_hub->async_pause_download(id);
    case GB_DOWNLOAD_RESUME: return s_hub->async_resume_download(id);
    case GB_DOWNLOAD_RETRY: return s_hub->async_retry_download(id);
    case GB_DOWNLOAD_REMOVE: return s_hub->async_remove_inactive_download(id);
    }
}
void gb_fetch_suggestions(uint64_t id, char const* engine, char const* query, bool is_private)
{
    HUB_OR_RETURN();
    s_hub->async_fetch_search_suggestions(utf8(engine), utf8(query), is_private ? WebView::IsPrivate::Yes : WebView::IsPrivate::No,
        [id](IPC::ReplyOr<Hub::RequestResponse> response) {
            if (!response.is_error())
                Event(GB_EVENT_SEARCH_SUGGESTIONS).id(id).s1(move(response.value().body)).send();
        });
}
void gb_frame_release(uint64_t token)
{
    if (s_hub)
        s_hub->done_reading(token);
    else
        held_frames().remove(token);
}

void gb_report_window(GbWindow const* window)
{
    HUB_OR_RETURN();
    WebView::WindowReport report;
    report.window_key = window->key;
    report.is_popup = window->is_popup;
    report.state = static_cast<WebView::WindowState>(window->state);
    report.is_focused = window->focused;
    report.is_closing = window->closing;
    report.is_private = window->is_private;
    report.bounds = { 0, 0, window->width, window->height };
    auto count = min(window->n_views, WebView::WindowReport::max_view_count);
    for (size_t i = 0; i < count; ++i)
        report.view_ids.append(window->views[i] ? Optional<u64> { window->views[i] } : Optional<u64> {});
    if (window->current >= 0 && static_cast<size_t>(window->current) < count)
        report.current_index = static_cast<u32>(window->current);
    s_hub->async_window_did_report(move(report));
}

void gb_window_request_done(uint64_t id, char const* error, uint64_t window)
{
    Questions<Optional<String>, Optional<u64>>::the().answer(id, error ? Optional<String> { utf8(error) } : Optional<String> {}, window ? Optional<u64> { window } : Optional<u64> {});
}
void gb_set_shortcuts(char const* shortcuts)
{
    browser_shortcuts().clear();
    for (auto line : StringView { shortcuts, strlen(shortcuts) }.split_view('\n'))
        browser_shortcuts().append(MUST(String::from_utf8(line)));
    HUB_OR_RETURN();
    s_hub->async_ui_info_changed(ui_info());
}
void gb_install_extension(char const* path)
{
    HUB_OR_RETURN();
    s_hub->async_install_extension_from_file(ByteString { path, strlen(path) });
}
void gb_extension_pin(char const* extension, bool pinned)
{
    HUB_OR_RETURN();
    s_hub->async_set_extension_pinned(utf8(extension), pinned);
}
void gb_extension_options(uint64_t id, char const* extension)
{
    HUB_OR_RETURN();
    s_hub->async_open_extension_options_page(id, utf8(extension));
}
void gb_extension_click(uint64_t id, char const* extension, bool sidebar)
{
    HUB_OR_RETURN();
    s_hub->async_extension_action_clicked(id, utf8(extension), sidebar);
}
void gb_sidebar_opened(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_extension_sidebar_opened(id);
}
void gb_history_visited(char const* url, char const* title, int64_t visits, int64_t time)
{
    HUB_OR_RETURN();
    s_hub->async_history_page_visited({ .url = utf8(url), .title = *title ? Optional<String> { utf8(title) } : Optional<String> {}, .visit_count = visits, .last_visit_time = UnixDateTime::from_milliseconds_since_epoch(time) });
}
void gb_history_removed(bool all, char const* const* urls, size_t count)
{
    HUB_OR_RETURN();
    // The engine takes no more at once.
    static constexpr size_t most = 100'000;
    size_t at = 0;
    do {
        Vector<String> part;
        for (; !all && at < count && part.size() < most; ++at)
            part.append(utf8(urls[at]));
        s_hub->async_history_pages_removed(all, part);
    } while (!all && at < count);
}
void gb_closed_tabs_changed(void)
{
    HUB_OR_RETURN();
    s_hub->async_closed_tabs_changed();
}
void gb_extension_shortcut(uint64_t id, char const* shortcut)
{
    HUB_OR_RETURN();
    s_hub->async_extension_command_activated(id, utf8(shortcut));
}
char* gb_extension_menu(uint64_t id)
{
    auto* view = find(id);
    return strdup(view ? menus_json(view->extension_menus).characters() : "[]");
}
char* gb_extension_button_menu(uint64_t id, char const* extension)
{
    HUB_OR_RETURN(strdup("[]"));
    auto items = s_hub->try_extension_button_menu_items(id, s_next_question++, utf8(extension));
    return strdup(items.is_error() ? "[]" : menus_json(items.value()).characters());
}
void gb_extension_menu_click(uint64_t id, uint64_t item)
{
    HUB_OR_RETURN();
    s_hub->async_view_click_extension_menu_item(id, item, 0);
}
void gb_view_set_pinned(uint64_t id, bool pinned)
{
    HUB_OR_RETURN();
    s_hub->async_view_set_pinned(id, pinned);
}
void gb_popup_adopt(uint64_t id, bool is_private, double scale)
{
    HUB_OR_RETURN();
    s_hub->adopt(id, is_private, scale);
    s_hub->async_view_set_system_theme(id, system_theme());
    s_hub->async_view_set_page_background_color_to_system_canvas(id, s_websites_dark);
}
void gb_picture_adopt(uint64_t id, bool is_private, double scale)
{
    HUB_OR_RETURN();
    s_hub->adopt(id, is_private, scale);
    find(id)->is_picture = true;
    s_hub->async_view_set_system_theme(id, system_theme());
    // The page may be slower than the window as that gets another size.
    s_hub->async_view_set_scales_frames_to_fit(id, true);
    s_hub->async_view_enable_picture_in_picture_controls(id);
}
void gb_picture_refuse(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_destroy_view(id);
}
void gb_picture_resized(uint64_t id, int32_t width, int32_t height)
{
    HUB_OR_RETURN();
    s_hub->async_pip_did_resize(id, { width, height });
}
void gb_picture_closed(uint64_t id, bool goes_on)
{
    HUB_OR_RETURN();
    s_hub->async_pip_did_close(id, goes_on);
}
void gb_popup_shown(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_extension_popup_did_show(id);
}
void gb_popup_dismissed(uint64_t id)
{
    HUB_OR_RETURN();
    s_hub->async_extension_popup_dismissed(id);
}
