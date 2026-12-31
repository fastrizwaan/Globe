// SPDX-License-Identifier: GPL-3.0-or-later
// Holds the mouse in its place while a page has it for itself, as games do. GTK has nothing for this, so it goes directly
// to the Wayland compositor.
#include "bridge.h"
#include <gdk/gdk.h>
#include <string.h>
#ifdef GDK_WINDOWING_WAYLAND
#    include <gdk/wayland/gdkwayland.h>
extern "C" {
#    include "pointer-constraints.h"
#    include "relative-pointer.h"
}

static zwp_pointer_constraints_v1* s_constraints;
static zwp_relative_pointer_manager_v1* s_motions;
static zwp_locked_pointer_v1* s_lock;
static zwp_relative_pointer_v1* s_motion;
static GbPointerMoved s_moved;
static GbPointerChanged s_held;
static GbPointerChanged s_freed;

// What the compositor offers does not change, so this is asked for once.
static bool find_globals(wl_display* display)
{
    if (s_constraints && s_motions)
        return true;
    // GTK must not miss its own events meanwhile.
    auto* queue = wl_display_create_queue(display);
    auto* wrapper = static_cast<wl_display*>(wl_proxy_create_wrapper(display));
    wl_proxy_set_queue(reinterpret_cast<wl_proxy*>(wrapper), queue);
    auto* registry = wl_display_get_registry(wrapper);
    wl_proxy_wrapper_destroy(wrapper);
    static wl_registry_listener const listener {
        .global = [](void*, wl_registry* registry, uint32_t name, char const* interface, uint32_t) {
            if (!strcmp(interface, zwp_pointer_constraints_v1_interface.name))
                s_constraints = static_cast<zwp_pointer_constraints_v1*>(wl_registry_bind(registry, name, &zwp_pointer_constraints_v1_interface, 1));
            else if (!strcmp(interface, zwp_relative_pointer_manager_v1_interface.name))
                s_motions = static_cast<zwp_relative_pointer_manager_v1*>(wl_registry_bind(registry, name, &zwp_relative_pointer_manager_v1_interface, 1)); },
        .global_remove = [](void*, wl_registry*, uint32_t) {},
    };
    wl_registry_add_listener(registry, &listener, nullptr);
    wl_display_roundtrip_queue(display, queue);
    wl_registry_destroy(registry);
    // GTK hands out the events of what is made with these.
    if (s_constraints)
        wl_proxy_set_queue(reinterpret_cast<wl_proxy*>(s_constraints), nullptr);
    if (s_motions)
        wl_proxy_set_queue(reinterpret_cast<wl_proxy*>(s_motions), nullptr);
    wl_event_queue_destroy(queue);
    return s_constraints && s_motions;
}

extern "C" bool gb_pointer_hold(void* gdk_surface, void* gdk_pointer, GbPointerChanged held, GbPointerMoved moved, GbPointerChanged freed)
{
    gb_pointer_let_go();
    if (!GDK_IS_WAYLAND_SURFACE(gdk_surface) || !GDK_IS_WAYLAND_DEVICE(gdk_pointer))
        return false;
    auto* display = gdk_wayland_display_get_wl_display(gdk_surface_get_display(GDK_SURFACE(gdk_surface)));
    auto* surface = gdk_wayland_surface_get_wl_surface(GDK_SURFACE(gdk_surface));
    auto* pointer = gdk_wayland_device_get_wl_pointer(GDK_DEVICE(gdk_pointer));
    if (!surface || !pointer || !find_globals(display))
        return false;
    s_held = held;
    s_moved = moved;
    s_freed = freed;
    // The compositor ends this by itself when the window is left.
    s_lock = zwp_pointer_constraints_v1_lock_pointer(s_constraints, surface, pointer, nullptr, ZWP_POINTER_CONSTRAINTS_V1_LIFETIME_ONESHOT);
    static zwp_locked_pointer_v1_listener const lock_listener {
        .locked = [](void*, zwp_locked_pointer_v1*) { s_held(); },
        .unlocked = [](void*, zwp_locked_pointer_v1*) { s_freed(); },
    };
    zwp_locked_pointer_v1_add_listener(s_lock, &lock_listener, nullptr);
    s_motion = zwp_relative_pointer_manager_v1_get_relative_pointer(s_motions, pointer);
    static zwp_relative_pointer_v1_listener const motion_listener {
        .relative_motion = [](void*, zwp_relative_pointer_v1*, uint32_t, uint32_t, wl_fixed_t x, wl_fixed_t y, wl_fixed_t, wl_fixed_t) {
            s_moved(wl_fixed_to_double(x), wl_fixed_to_double(y)); },
    };
    zwp_relative_pointer_v1_add_listener(s_motion, &motion_listener, nullptr);
    return true;
}
extern "C" void gb_pointer_let_go()
{
    if (s_motion)
        zwp_relative_pointer_v1_destroy(s_motion);
    if (s_lock)
        zwp_locked_pointer_v1_destroy(s_lock);
    s_motion = nullptr;
    s_lock = nullptr;
}
#else
extern "C" bool gb_pointer_hold(void*, void*, GbPointerChanged, GbPointerMoved, GbPointerChanged) { return false; }
extern "C" void gb_pointer_let_go() { }
#endif
