/* The C interface between Globe's Rust frontend and the Ladybird engine.
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Everything here must be called on the GLib main thread. Strings are UTF-8, and those in an event are only valid
 * during the callback. */
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    GB_EVENT_STATE = 1,        /* s1 url, s2 title, a flags (GB_STATE_*), x zoom, s3 crash reason */
    GB_EVENT_FAVICON,          /* data/a/b/c: BGRA pixels, width, height, stride; none if data is NULL */
    GB_EVENT_LOAD_FINISH,      /* s1 url */
    GB_EVENT_VISIT,            /* s1 url, s2 title: a page to record in the history */
    GB_EVENT_VISIT_TITLE,      /* s1 url, s2 title */
    GB_EVENT_LINK_HOVER,       /* s1 url, or NULL when the pointer left the link */
    GB_EVENT_CURSOR,           /* s1 CSS cursor name */
    GB_EVENT_TOOLTIP,          /* s1 text or NULL */
    GB_EVENT_CLOSE,            /* the page is gone, remove its tab */
    GB_EVENT_ACTIVATE,         /* show this tab */
    GB_EVENT_NEW_TAB,          /* id new view (0: open s1 yourself), a activate, b private, c wants a window */
    GB_EVENT_KEY_UNHANDLED,    /* id the input ID given to gb_view_key */
    GB_EVENT_FIND_RESULT,      /* a current index, b total or -1 */
    GB_EVENT_ALERT,            /* s1 message */
    GB_EVENT_CONFIRM,          /* s1 message */
    GB_EVENT_PROMPT,           /* s1 message, s2 default */
    GB_EVENT_DISMISS_DIALOG,   /* a: accept rather than dismiss */
    GB_EVENT_BEFORE_UNLOAD,    /* id */
    GB_EVENT_EXTERNAL_URL,     /* id, s1 url, s2 application */
    GB_EVENT_PERMISSION,       /* id, a kind (0 camera, 1 location, 2 microphone, 3 notifications), s1 origin */
    GB_EVENT_CANCEL_PERMISSION,
    GB_EVENT_PASTE_CONFIRM,    /* id */
    GB_EVENT_AUTH,             /* id, s1 url */
    GB_EVENT_CANCEL_AUTH,      /* id */
    GB_EVENT_FILE_PICKER,      /* id, a multiple, s1 newline-separated filters */
    GB_EVENT_COLOR_PICKER,     /* id, a 0xAARRGGBB */
    GB_EVENT_DATE_PICKER,      /* id, s1 input type, s2 value */
    GB_EVENT_WITHDRAW_PICKER,  /* a kind (0 file, 1 color, 2 date) */
    GB_EVENT_SELECT,           /* id, a/b/c/d rect, s1 JSON items, x whether they are suggestions for a text field, which keeps the keyboard */
    GB_EVENT_CLOSE_SELECT,
    GB_EVENT_CONTEXT_MENU,     /* a/b position, c flags (GB_MENU_*), s1 link, s2 image or media URL, s3 selected text, x speed of the media */
    GB_EVENT_FULLSCREEN,       /* a on */
    GB_EVENT_DOWNLOAD,         /* id, a status, b bytes, c total or -1, d private, s1 url, s2 path, s3 error */
    GB_EVENT_DOWNLOAD_REMOVED, /* id */
    GB_EVENT_DOWNLOAD_PATH,    /* id, s1 suggested file name */
    GB_EVENT_SET_CLIPBOARD,    /* s1 text, a primary selection */
    GB_EVENT_READ_CLIPBOARD,   /* id, a primary selection, b wants an item rather than text */
    GB_EVENT_SET_CLIPBOARD_ITEM, /* s1 MIME type, data/a bytes, b first of the item, c last of the item */
    GB_EVENT_NOTIFICATION,     /* id, s1 title, s2 body */
    GB_EVENT_NOTIFICATION_CLOSE,
    GB_EVENT_ERROR,            /* s1 message */
    GB_EVENT_INPUT_METHOD,     /* a enabled, b/c/d/x caret rect */
    GB_EVENT_VALIDATION,       /* s1 message */
    GB_EVENT_SEARCH_SUGGESTIONS, /* id, s1 body */
    GB_EVENT_QUIT,
    GB_EVENT_SETTINGS,         /* s1 all engine settings as JSON, id the last change that is in them */
    GB_EVENT_DISCONNECTED,
    GB_EVENT_FRAME_RETIRED,    /* the memory of the last frame is wanted back, as the page is out of sight */
    GB_EVENT_DISCARD,          /* the page was not seen for long: answer with gb_view_discard or gb_view_keep */
    GB_EVENT_EXTENSION_ICON,   /* id, data/a/b/c: as for GB_EVENT_FAVICON. The next GB_EVENT_EXTENSIONS uses it */
    GB_EVENT_EXTENSIONS,       /* s1 JSON: the buttons of the extensions, which name their icons by ID */
    GB_EVENT_EXTENSION_SHORTCUTS, /* s1 shortcuts, one in each line, s2 those for private windows */
    GB_EVENT_POPUP_OPEN,       /* view the page that it is for, id its own view, a/b size, s1 extension. Hidden until it is ready */
    GB_EVENT_POPUP_RESIZE,     /* a/b size */
    GB_EVENT_POPUP_SHOW,
    GB_EVENT_POPUP_CLOSE,
    GB_EVENT_EXTENSION_PROMPT, /* id, a whether it is to be installed, b signed, c an update, s1 title, s2 JSON texts */
    GB_EVENT_EXTENSION_PROMPT_CLOSE, /* id */
    GB_EVENT_EXTENSION_NOTICE, /* s1 title, s2 text */
    GB_EVENT_CHOOSE_EXTENSION, /* the user wants to install one from a file */
    GB_EVENT_WINDOW_REQUEST,   /* id, s1 JSON: what an extension wants done with tabs and windows */
    GB_EVENT_NOTHING_TO_SCROLL, /* a -1 or 1: fingers on a touchpad go left or right, which nothing in the page wants */
    GB_EVENT_MEDIA_ART,        /* data/a/b/c: as for GB_EVENT_FAVICON, or none. For the next GB_EVENT_MEDIA */
    GB_EVENT_MEDIA,            /* what plays: id 0 if nothing does, a plays, b length or -1, c position or -1 (in microseconds), d a bit for each action,
                                  x speed, s1 title, s2 artist, s3 album */
    GB_EVENT_AWAKE,            /* a whether the page wants the screen to stay on */
    GB_EVENT_DROP_UNUSED,      /* id of the drop, of which the page made no use */
    GB_EVENT_HIGHLIGHT,        /* s1 the link to the text of the last context menu, if there can be one */
    GB_EVENT_PICTURE_OPEN,     /* id the view of a window for a video of this view, a/b the size of the video */
    GB_EVENT_PICTURE_HIDE,
    GB_EVENT_PICTURE_SIZE,     /* a/b the size of the video */
    GB_EVENT_PICTURE_CLOSE,    /* the window has to go, and its view with it */
    GB_EVENT_PICTURE_CONTROL,  /* a 1 back to the page of the video, 0 close */
    GB_EVENT_PICTURE_PRESS,    /* a whether the page keeps the press that it got last to itself */
    GB_EVENT_POINTER_LOCK,     /* a whether the page has the mouse for itself */
    GB_EVENT_SPELLING,         /* the next context menu is for a misspelled word: s1 the word, s2 guesses in lines */
    GB_EVENT_SIDEBAR_OPEN,     /* id its view, a the window, s1 extension */
    GB_EVENT_SIDEBAR_SHOW,     /* a whether it is seen */
    GB_EVENT_SIDEBAR_CLOSE,
    GB_EVENT_PLACES,           /* id, a what an extension wants (GbPlaces). For the history: s1 text, b/c the first and last time in ms, d the most pages.
                                  For a tab to restore: b whether it is a certain one, c which */
    GB_EVENT_PASSKEY_CHOICE,   /* id, a WebView::PasskeyChoiceKind, s1 site, s2 JSON names */
    GB_EVENT_SECURITY_KEY,     /* id, a whether it is for a new passkey, s1 site, data/b a QR code, with a byte for each module */
    GB_EVENT_PHONE_PROMPT,     /* a WebView::PhonePromptState */
    GB_EVENT_PIN,              /* id, a WebView::PinPromptReason, s1 site */
    GB_EVENT_PASSKEY_DISMISS,  /* id the question that is over, or 0 for any */
    GB_EVENT_PASSKEY_MESSAGE,  /* a WebView::PasskeyMessage, s1 site */
    GB_EVENT_SCREENSHOT,       /* the user wants to take one */
    GB_EVENT_SNAPSHOT,         /* data/a/b/c: as for GB_EVENT_FAVICON, or none: what is seen of the page */
    GB_EVENT_SAVED,            /* s1 what it is, s2 path */
} GbEventKind;

enum { GB_STATE_LOADING = 1, GB_STATE_BACK = 2, GB_STATE_FORWARD = 4, GB_STATE_CRASHED = 8, GB_STATE_AUDIO = 16, GB_STATE_MUTED = 32 };
enum { GB_MENU_EDITABLE = 1, GB_MENU_IMAGE_COPY = 2, GB_MENU_INSPECT = 4, GB_MENU_IMAGE = 8, GB_MENU_MEDIA = 16, GB_MENU_LINK = 32,
    GB_MENU_CAN_UNDO = 64, GB_MENU_CAN_REDO = 128, GB_MENU_EXTENSIONS = 256,
    /* Of the media: */
    GB_MENU_VIDEO = 512, GB_MENU_PLAYS = 1024, GB_MENU_MUTED = 2048, GB_MENU_CONTROLS = 4096, GB_MENU_LOOPS = 8192, GB_MENU_FILLS_SCREEN = 16384,
    GB_MENU_SPEED = 32768,
    /* A GB_EVENT_HIGHLIGHT follows. */
    GB_MENU_HIGHLIGHT = 65536,
    GB_MENU_IS_PICTURE = 131072, GB_MENU_CAN_BE_PICTURE = 262144 };

typedef struct {
    int32_t kind;
    uint64_t view, id;
    int64_t a, b, c, d;
    double x;
    const char *s1, *s2, *s3;
    const uint8_t* data;
} GbEvent;

/* A frame to show. Either pixels is set, or n_planes is not 0 and the file descriptors are the callee's to close.
 * Call gb_frame_release with the token once nothing reads the frame anymore. */
typedef struct {
    uint64_t view, token;
    int32_t width, height, stride; /* of the painted part, in device pixels */
    const uint8_t* pixels;         /* BGRA, premultiplied */
    uint32_t fourcc, n_planes;
    uint64_t modifier;
    int32_t buffer_width, buffer_height;
    int32_t fds[4];
    uint32_t offsets[4], strides[4];
} GbFrame;

typedef void (*GbEventCallback)(const GbEvent*);
typedef void (*GbFrameCallback)(const GbFrame*);

/* Starts the engine. engine_root holds bin, lib, libexec and share. Returns 0, or -1 after a failure, or 1 if
 * another process uses the profile. */
int gb_init(const char* engine_root, const char* profile_path, bool dark, GbEventCallback, GbFrameCallback);
// Has websites take this for a phone, or not. Pages that are open notice it once they load again.
void gb_set_mobile(bool mobile);
void gb_set_proxy(const char* address); /* before gb_start */
void gb_set_screen(int32_t width, int32_t height); /* in device pixels */
void gb_shutdown(void);
void gb_ui_started(void);
/* Whether the interface is dark, whether websites are asked to be, and the color for selected text, as 0xRRGGBB. */
void gb_set_theme(bool interface_dark, bool websites_dark, uint32_t accent);
/* Whether frames may stay in GPU memory. The modifiers are those that GTK can import, and only count before gb_init. */
void gb_set_accept_dmabuf(bool);
void gb_set_dmabuf_modifiers(const uint64_t* modifiers, size_t count);
/* Sends a JSON object of changed engine settings. Returns the number of the change, for GB_EVENT_SETTINGS. */
uint64_t gb_update_settings(const char* json);
char* gb_settings_json(void);
void gb_string_free(char*);

/* What the user typed as a URL, or NULL if it looks like a search. */
char* gb_url_from_input(const char* text);
char* gb_url_for_display(const char* url);
/* The domain that somebody registered, such as example.co.uk for www.example.co.uk, or NULL. */
char* gb_registrable_domain(const char* url);

uint64_t gb_view_new(bool is_private, double scale, uint64_t page_host);
void gb_view_destroy(uint64_t view);
/* Keeps what a page needs to come back after its view is destroyed. Returns 0 if the page has to stay. */
uint64_t gb_view_discard(uint64_t view);
void gb_view_keep(uint64_t view);
/* Brings a discarded page back in a new view. If this returns false, its address has to be loaded instead. */
bool gb_view_restore(uint64_t view, uint64_t discarded);
void gb_forget_discarded(uint64_t discarded);
/* Tells the engine of a window as it is now, for extensions. A tab without a page has 0 for its view. */
typedef struct {
    uint64_t key;
    bool is_private, is_popup, focused, closing;
    int32_t state; /* 0 normal, 1 minimized, 2 maximized, 3 fullscreen */
    int32_t width, height;
    const uint64_t* views;
    size_t n_views;
    int64_t current; /* the tab that is shown, or -1 */
} GbWindow;
void gb_report_window(const GbWindow*);
void gb_window_request_done(uint64_t request, const char* error, uint64_t window); /* NULL, and 0, for none */
/* The shortcuts that extensions cannot have, one in each line. */
void gb_set_shortcuts(const char* shortcuts);
void gb_install_extension(const char* path);
void gb_extension_pin(const char* extension, bool pinned);
void gb_extension_options(uint64_t view, const char* extension);
void gb_extension_click(uint64_t view, const char* extension, bool sidebar);
void gb_sidebar_opened(uint64_t view); /* after gb_popup_adopt */
/* Of what is not in private windows. The time is in milliseconds. */
void gb_history_visited(const char* url, const char* title, int64_t visits, int64_t time);
void gb_history_removed(bool all, const char* const* urls, size_t count);
void gb_closed_tabs_changed(void);
void gb_extension_shortcut(uint64_t view, const char* shortcut);
/* The items that extensions add to the last context menu, or to the menu of the button of one, as JSON. */
char* gb_extension_menu(uint64_t view);
char* gb_extension_button_menu(uint64_t view, const char* extension);
void gb_extension_menu_click(uint64_t view, uint64_t item);
void gb_view_set_pinned(uint64_t view, bool pinned);
void gb_popup_adopt(uint64_t view, bool is_private, double scale);
void gb_popup_shown(uint64_t view);
void gb_popup_dismissed(uint64_t view); /* the view still has to be destroyed */
/* Forgets the cookies and site data of private views, once the last private window is gone. */
void gb_reset_private_session(void);
void gb_view_refresh(uint64_t view); /* reports the state of an adopted view */
void gb_view_load(uint64_t view, const char* url);
void gb_view_reload(uint64_t view, bool bypass_cache);
void gb_view_stop(uint64_t view);
void gb_view_go(uint64_t view, int32_t delta);
void gb_view_set_viewport(uint64_t view, int32_t width, int32_t height, double scale);
/* The engine keeps a clock for each window, by which its pages paint. */
void gb_view_set_frame_rate(uint64_t view, uint64_t window, double frames_per_second);
/* Sets that clock: the pages of the window paint at this time, and each interval after it. Both are in microseconds. */
void gb_set_paint_time(uint64_t window, int64_t time, int64_t interval);
void gb_view_set_visible(uint64_t view, bool visible);
/* Only the page believes that it is shown. */
void gb_view_set_awake(uint64_t view, bool awake);
void gb_view_set_focus(uint64_t view, bool focused);
void gb_view_set_fullscreen(uint64_t view, bool fullscreen);
void gb_view_exit_fullscreen(uint64_t view);
void gb_view_zoom(uint64_t view, int32_t direction); /* -1, 0 to reset, 1 */
void gb_view_toggle_mute(uint64_t view);
void gb_view_request_close(uint64_t view);
void gb_active_view_changed(uint64_t view);

typedef enum { GB_EDIT_UNDO, GB_EDIT_REDO, GB_EDIT_CUT, GB_EDIT_COPY, GB_EDIT_PASTE, GB_EDIT_PASTE_PLAIN, GB_EDIT_SELECT_ALL,
    GB_EDIT_COPY_IMAGE, GB_EDIT_INSPECT, GB_EDIT_VIEW_SOURCE, GB_EDIT_SCREENSHOT, GB_EDIT_SCREENSHOT_VISIBLE } GbEdit;
void gb_view_edit(uint64_t view, GbEdit);
void gb_view_take_snapshot(uint64_t view); /* the answer is GB_EVENT_SNAPSHOT */
void gb_view_save_picture(uint64_t view, const uint8_t* pixels, int32_t width, int32_t height, size_t stride); /* a part of that one */
typedef enum { GB_FOLLOW_HERE, GB_FOLLOW_NEW_TAB, GB_FOLLOW_NEW_WINDOW, GB_FOLLOW_PRIVATE_WINDOW, GB_FOLLOW_SAVE } GbFollow;
/* Follows the link of the last context menu, or saves what it leads to. A menu is good for one of these. */
void gb_view_follow_menu_link(uint64_t view, GbFollow);
/* The same for its image, video or audio. */
void gb_view_follow_menu_media(uint64_t view, GbFollow);
typedef enum { GB_MEDIA_PLAY, GB_MEDIA_MUTE, GB_MEDIA_CONTROLS, GB_MEDIA_LOOP, GB_MEDIA_FULLSCREEN, GB_MEDIA_PICTURE } GbMedia;
/* Turns something of the media of the last context menu on or off. */
void gb_view_menu_media(uint64_t view, GbMedia);
void gb_view_menu_media_speed(uint64_t view, double speed);
/* Files that are dragged over the page: 0 they come, with their paths in lines, 1 they move, 2 they leave, 3 they are dropped. Returns the ID of the event. */
uint64_t gb_view_drag(uint64_t view, int32_t type, double x, double y, uint32_t modifiers, const char* paths);
void gb_picture_adopt(uint64_t view, bool is_private, double scale);
/* For a view that no window was made for. */
void gb_picture_refuse(uint64_t view);
void gb_picture_resized(uint64_t view, int32_t width, int32_t height);
/* The user closed the window. The video can go on in its page. */
void gb_picture_closed(uint64_t view, bool goes_on);
/* While a page has the mouse for itself, its place stays the same, and only this tells how far it moved, in pixels of the screen. */
void gb_view_mouse_by(uint64_t view, double x, double y, double dx, double dy, uint32_t buttons, uint32_t modifiers);
/* The mouse is held, which the page waits for. */
void gb_view_has_pointer(uint64_t view);
void gb_view_exit_pointer_lock(uint64_t view);
/* Holds the mouse at its place in a GdkSurface, for a GdkDevice, until it is let go, or freed by the desktop. False if that does not work here. */
typedef void (*GbPointerMoved)(double dx, double dy);
typedef void (*GbPointerChanged)(void);
bool gb_pointer_hold(void* surface, void* device, GbPointerChanged held, GbPointerMoved, GbPointerChanged freed);
void gb_pointer_let_go(void);
/* For the misspelled word of the last context menu: 0 puts this text in its place, 1 ignores this word, 2 learns it. */
void gb_view_correct(uint64_t view, int32_t what, const char* text);
void gb_set_spelling(bool on);
/* What to do with the media that plays, by the number of the action in MediaSessionAction. The value is in seconds. */
void gb_media_action(int32_t action, double value);
void gb_view_find(uint64_t view, const char* text, bool match_case);
void gb_view_find_step(uint64_t view, int32_t direction);
void gb_view_find_end(uint64_t view);

/* Input, in device pixels. Modifiers: 1 alt, 2 ctrl, 4 shift, 8 super. Buttons: 1, 2 right, 4 middle, 8 back, 16 forward. */
enum { GB_MOUSE_DOWN, GB_MOUSE_UP, GB_MOUSE_MOVE, GB_MOUSE_LEAVE };
void gb_view_mouse(uint64_t view, int32_t type, double x, double y, uint32_t button, uint32_t buttons, uint32_t modifiers, int32_t clicks);
void gb_view_scroll(uint64_t view, double x, double y, double dx, double dy, bool precise, int32_t phase, uint32_t modifiers);
void gb_view_pinch(uint64_t view, double x, double y, double scale_delta, bool continues);
void gb_view_key(uint64_t view, uint64_t input_id, bool down, uint32_t keyval, uint32_t keycode, uint32_t unmodified, uint32_t modifiers, bool repeat);
void gb_view_ime_commit(uint64_t view, const char* text);
void gb_view_ime_preedit(uint64_t view, const char* text);

/* Answers to the requests in events. */
void gb_answer_alert(uint64_t id);
void gb_answer_prompt(uint64_t id, const char* text); /* also for a date or a time, and NULL cancels */
void gb_answer_yes_no(uint64_t id, bool yes);
void gb_answer_permission(uint64_t id, int32_t outcome); /* 0 always, 1 once, 2 block, 3 dismissed */
void gb_answer_auth(uint64_t id, const char* user, const char* password);
void gb_answer_files(uint64_t id, const char* const* paths, size_t count);
void gb_answer_color(uint64_t view, uint64_t id, bool picked, uint32_t argb);
void gb_answer_select(uint64_t view, uint64_t id, int64_t item); /* -1 for none */
void gb_answer_download_path(uint64_t id, const char* path);
void gb_answer_passkey_choice(uint64_t id, int64_t index); /* -1 for none */
void gb_answer_pin(uint64_t id, const char* pin); /* NULL cancels */
typedef enum { GB_PLACES_IDLE_TIME, GB_PLACES_HISTORY, GB_PLACES_BOOKMARKS, GB_PLACES_CLOSED_TABS, GB_PLACES_RESTORE_TAB } GbPlaces;
/* A number of seconds, JSON, or an error or NULL with the view of the tab. */
void gb_answer_places(uint64_t id, GbPlaces what, const char* text, uint64_t number);
void gb_answer_clipboard_text(uint64_t id, const char* text);
void gb_answer_clipboard_item(uint64_t id, const char* const* types, const uint8_t* const* data, const size_t* sizes, size_t count);
void gb_notification_result(uint64_t id, int32_t what); /* 0 shown, 1 clicked, 2 closed */

enum { GB_DOWNLOAD_CANCEL, GB_DOWNLOAD_PAUSE, GB_DOWNLOAD_RESUME, GB_DOWNLOAD_RETRY, GB_DOWNLOAD_REMOVE };
void gb_download_control(uint64_t id, int32_t what);

void gb_fetch_suggestions(uint64_t id, const char* engine_name, const char* query, bool is_private);
void gb_frame_release(uint64_t token);

#ifdef __cplusplus
}
#endif
