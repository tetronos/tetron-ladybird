/*
 * tetron_ui.h: the contract between the terminal UI (Rust, ui/) and the engine
 * adapter (C++, frontend/).
 *
 * Why a message ABI: the UI knows nothing about Ladybird and the adapter knows
 * nothing about terminals. Ladybird API changes stay in frontend/, terminal work
 * stays in ui/, and the UI can be driven by a test harness without an engine.
 *
 * Threads: every tetron_ui_* call below is made by the engine on its main
 * thread. The UI runs its own input and render threads. When the UI has
 * messages for the engine it writes one byte to the wake fd given to
 * tetron_ui_start(); the engine then calls tetron_ui_poll() until it returns 0.
 *
 * Coordinates: all positions sent to the engine are in page device pixels
 * (0,0 = top-left of the page area), the same units as the frames the engine
 * sends. The UI picks the page size and device pixel ratio
 * (tetron_ui_viewport) so the page lays out as if each terminal cell were the
 * size of a real terminal cell, then renders it small enough to sample.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct tetron_ui tetron_ui;

/* Message kinds, UI to engine. */
enum tetron_msg_kind {
    TETRON_MSG_QUIT = 1,       /* leave the browser */
    TETRON_MSG_NAVIGATE = 2,   /* text = URL or search words, tab */
    TETRON_MSG_HISTORY = 3,    /* a = delta (-1 back, +1 forward), tab */
    TETRON_MSG_RELOAD = 4,     /* tab */
    TETRON_MSG_STOP = 5,       /* tab */
    TETRON_MSG_KEY = 6,        /* a = Unicode code point or 0, b = tetron_key, modifiers, tab */
    TETRON_MSG_MOUSE_DOWN = 7, /* x, y, a = tetron_button, modifiers, tab */
    TETRON_MSG_MOUSE_UP = 8,   /* x, y, a = tetron_button, modifiers, tab */
    TETRON_MSG_MOUSE_MOVE = 9, /* x, y, modifiers, tab */
    TETRON_MSG_WHEEL = 10,     /* x, y, a = delta x, b = delta y (device pixels), modifiers, tab */
    TETRON_MSG_PASTE = 11,     /* text, tab */
    TETRON_MSG_RESIZE = 12,    /* the viewport changed: read it with tetron_ui_viewport() */
    TETRON_MSG_ZOOM = 13,      /* a = zoom in percent, tab */
    TETRON_MSG_NEW_TAB = 14,   /* text = URL or search words, or NULL for a blank tab; a = 1 to open in the background, 2 for an image at its full size */
    TETRON_MSG_CLOSE_TAB = 15, /* tab */
    TETRON_MSG_ACTIVATE_TAB = 16, /* tab */
    TETRON_MSG_DOWNLOAD = 17,  /* text = URL to save to the downloads directory, tab */
    TETRON_MSG_MEDIA = 18,     /* a = tetron_media_action, for the media of the last context menu, tab */
    TETRON_MSG_FIND = 19,      /* a = tetron_find_step; text = the query for TETRON_FIND_SEARCH; tab */
    TETRON_MSG_DIALOG = 20,    /* the page's dialog closed: a = 1 OK, 0 Cancel; text = the prompt answer (OK only); tab */
    TETRON_MSG_SELECT = 21,    /* the <select> list closed: a = the chosen item's id, or -1 for none; tab */
    TETRON_MSG_SCREENSHOT = 22, /* save a picture of the whole page to the downloads directory; tab */
    TETRON_MSG_SOURCE = 23,    /* the page source, for the pager: answered with tetron_ui_source; tab */
    TETRON_MSG_SEARCH = 25,    /* text = words to search for in a new foreground tab, never taken as an address */
    TETRON_MSG_SUGGEST = 24,   /* address field typed: a = query id, text = the text (empty: none); answered with tetron_ui_suggestions */
    TETRON_MSG_LINKS = 26,     /* link labels: list what can be clicked on screen, answered with tetron_ui_links; tab */
    TETRON_MSG_LINK_CLICK = 27, /* a = index in the last tetron_ui_links list: click it, where it is now; tab */
    TETRON_MSG_SCREEN = 29,    /* the shared screen: a = 1, text = a line of it (JSON: cells, or a picture as {"t":"jpeg"}); a = 0, it ended, text = what went wrong or NULL; tab */
    TETRON_MSG_SCREEN_STOP = 30, /* the user stops sharing the desktop; tab */
    TETRON_MSG_FOCUS_START = 28, /* the start page loaded: cursor into its search box; keys after this wait until it is there; tab */
};

/* Find in page. The engine answers each step with tetron_ui_find_result. */
enum tetron_find_step {
    TETRON_FIND_SEARCH = 0,    /* search for text (case-insensitive), from the start */
    TETRON_FIND_NEXT = 1,
    TETRON_FIND_PREVIOUS = -1,
    TETRON_FIND_END = 2,       /* the bar closed: the current match stays selected */
};

enum tetron_media_action {
    TETRON_MEDIA_TOGGLE_PLAY = 0,
    TETRON_MEDIA_TOGGLE_MUTE = 1,
    TETRON_MEDIA_TOGGLE_CONTROLS = 2,
    TETRON_MEDIA_TOGGLE_LOOP = 3,
};

/* Non-character keys. A typed character has key TETRON_KEY_NONE and its code point in a. */
enum tetron_key {
    TETRON_KEY_NONE = 0,
    TETRON_KEY_UP,
    TETRON_KEY_DOWN,
    TETRON_KEY_LEFT,
    TETRON_KEY_RIGHT,
    TETRON_KEY_BACKSPACE,
    TETRON_KEY_ENTER,
    TETRON_KEY_TAB,
    TETRON_KEY_ESCAPE,
    TETRON_KEY_DELETE,
    TETRON_KEY_HOME,
    TETRON_KEY_END,
    TETRON_KEY_PAGE_UP,
    TETRON_KEY_PAGE_DOWN,
    TETRON_KEY_F1, /* F1..F12 are TETRON_KEY_F1 + 0..11 */
};

enum tetron_button {
    TETRON_BUTTON_LEFT = 1,
    TETRON_BUTTON_RIGHT = 2,
    TETRON_BUTTON_MIDDLE = 4,
};

enum tetron_modifier {
    TETRON_MOD_SHIFT = 1,
    TETRON_MOD_ALT = 2,
    TETRON_MOD_CTRL = 4,
    TETRON_MOD_SUPER = 8,
};

typedef struct {
    uint32_t kind;      /* tetron_msg_kind */
    uint32_t tab;       /* tab id, 0 = current tab */
    int32_t x, y;       /* position, page device pixels */
    int32_t a, b;       /* kind specific */
    uint32_t modifiers; /* tetron_modifier bits */
    const char* text;   /* UTF-8, NUL terminated, valid until the next tetron_ui_poll() */
} tetron_msg;

/* Options that do their work and exit before anything else starts (--help,
 * --import-bookmarks, --export-bookmarks): the exit status, or -1 to go on. */
int tetron_ui_cli(int argc, char const* const* argv);

/* --dump URL (a page as text) or --search WORDS (its results): print and exit,
 * no terminal UI. */
typedef struct {
    char const* url;
    char const* profile; /* engine profile, NULL for a temporary one */
    uint32_t width;      /* columns to wrap at, 0 for no wrapping */
    uint32_t wait_ms;    /* unchanged this long after loading */
    uint32_t timeout_s;
    int links;
    int search; /* --search: url is a results page, print its results */
} tetron_dump;

/* -1 without --dump or --search, 0 with *out filled, else the exit status. */
int tetron_ui_dump_options(int argc, char const* const* argv, tetron_dump* out);

/* Takes over the terminal on terminal_fd (raw mode, mouse reporting, alternate
 * screen) and starts the UI threads. wake_fd: write end of a pipe the engine
 * watches. argc/argv: the program arguments, for UI options. NULL on failure. */
tetron_ui* tetron_ui_start(int terminal_fd, int wake_fd, int argc, char const* const* argv);

/* Restores the terminal and stops the UI threads. */
void tetron_ui_stop(tetron_ui*);

/* Next message for the engine into *out. 1 if there was one, 0 if none. */
int tetron_ui_poll(tetron_ui*, tetron_msg* out);

/* The tab shows one image (its own address), or a page. An image is painted at
 * the terminal's resolution: a RESIZE message follows when that changes. */
void tetron_ui_image_page(tetron_ui*, uint32_t tab, bool image);

/* The page size in device pixels and the device pixel ratio to lay it out with. */
void tetron_ui_viewport(tetron_ui*, uint32_t* width, uint32_t* height, double* device_pixel_ratio);

/* Device pixels per terminal cell: 2 x 4 for cells, a multiple of it when
 * page pictures are shown as Kitty images (the frame then has about the
 * terminal's resolution). Changes with the viewport. */
void tetron_ui_cell_pixels(tetron_ui*, uint32_t* width, uint32_t* height);

/* Whether the UI shows page pictures as images: the engine then sends their
 * rects (tetron_ui_page_media) with each frame's text. */
bool tetron_ui_images(tetron_ui*);

/* The URL to open first (command line or start page). Valid until tetron_ui_stop(). */
char const* tetron_ui_start_url(tetron_ui*);

/* Whether pages get the cell font stylesheet (monospace, one cell per
 * character, one row per line), so page text and terminal cells line up.
 * On by default; --no-cell-fonts turns it off. */
bool tetron_ui_cell_fonts(tetron_ui*);

/* A new frame of a tab: BGRA8888 rows of stride bytes. The UI copies what it needs. */
void tetron_ui_frame(tetron_ui*, uint32_t tab, uint8_t const* bgra, uint32_t width, uint32_t height, uint32_t stride);

/* What the status and tab lines show for a tab. Strings are copied. */
void tetron_ui_page_state(tetron_ui*, uint32_t tab, char const* url, char const* title, bool loading, bool can_go_back, bool can_go_forward);

/* Whether a tab uses the camera and the microphone right now. The UI shows it
 * in its own rows, where no page can draw. */
void tetron_ui_capture(tetron_ui*, uint32_t tab, bool camera, bool microphone, bool screen);

/* Sharing the screen with a page. Available: the sources there are here, as
 * bits. After a start (false: another share runs) TETRON_MSG_SCREEN messages
 * bring the pictures or cells, and one with a = 0 the end, also after a stop or
 * a failed start. */
enum tetron_screen_source {
    TETRON_SCREEN_TETRON_WM = 1, /* the tetron-wm desktop, as cells */
    TETRON_SCREEN_WHOLE = 2,     /* all of the screen (X11, macOS), as pictures */
    TETRON_SCREEN_NEEDS_FFMPEG = 4, /* only a hint: the whole screen could be shared with ffmpeg installed */
};
uint32_t tetron_ui_screen_available(void);
bool tetron_ui_screen_start(tetron_ui*, uint32_t tab, uint32_t source);
void tetron_ui_screen_stop(tetron_ui*, uint32_t tab);

/* The link under the mouse, or NULL when none. */
void tetron_ui_hovered_link(tetron_ui*, uint32_t tab, char const* url);

/* What can be clicked on screen (links, buttons, fields), in answer to
 * TETRON_MSG_LINKS. The box is in page device pixels, cut to what shows; url is
 * NULL unless it is a link that can open in another tab. Copied. */
typedef struct {
    int32_t x, y, w, h;
    char const* url;
} tetron_link;
void tetron_ui_links(tetron_ui*, uint32_t tab, tetron_link const* links, uint32_t count);

/* One character of page text: where it is drawn, as the engine laid it out. */
typedef struct {
    int32_t x, y;     /* top-left of the glyph, page device pixels */
    int32_t height;   /* line height, page device pixels */
    char text[16];    /* one grapheme, UTF-8, NUL terminated */
    uint32_t fg;      /* 0xRRGGBB */
    uint32_t bg;      /* 0xRRGGBB, or TETRON_NO_BG: whatever the page pixels show */
    uint32_t flags;   /* tetron_text_flag bits */
    uint32_t run;     /* same value for the characters of one line of one text node */
} tetron_text_char;

#define TETRON_NO_BG 0xFF000000u

enum tetron_text_flag {
    TETRON_TEXT_BOLD = 1,
    TETRON_TEXT_ITALIC = 2,
    TETRON_TEXT_UNDERLINE = 4,
    TETRON_TEXT_LINK = 8,
    /* The text a form field holds: fg and bg are unknown (the tree has no
     * color for controls), so the UI takes the background from the pixels
     * and picks black or white text on it. */
    TETRON_TEXT_FIELD = 16,
    /* Hint text (an empty field's placeholder): drawn halfway between the
     * text color and the background. */
    TETRON_TEXT_DIM = 32,
    /* A radio button or checkbox: text is the glyph for its state, and x, y,
     * height give its box, taken as square. The UI replaces the box's pixels
     * with the glyph. */
    TETRON_TEXT_TOGGLE = 64,
    /* The text cursor of the page is at the start of this character. */
    TETRON_TEXT_CARET = 128,
};

/* All visible text of a tab, replacing what was sent before. Copied. */
void tetron_ui_page_text(tetron_ui*, uint32_t tab, tetron_text_char const* chars, uint32_t count);

/* A picture on the page: img, video, canvas or svg, in page device pixels
 * (unclipped: the UI clips to the page area). */
enum tetron_media_kind {
    TETRON_MEDIA_KIND_IMAGE = 0,
    TETRON_MEDIA_KIND_VIDEO = 1,
    TETRON_MEDIA_KIND_CANVAS = 2,
    TETRON_MEDIA_KIND_SVG = 3,
    // An iframe: its whole box (other sites can not be looked into).
    TETRON_MEDIA_KIND_FRAME = 4,
    // A small picture or CSS-drawn icon: shown only over its own box, so the
    // text in the rest of its cells stays.
    TETRON_MEDIA_KIND_ICON = 5,
};

typedef struct {
    int32_t x, y, w, h;
    uint32_t kind; /* tetron_media_kind */
    uint32_t id;   /* stable per element for the life of a document */
} tetron_media_rect;

/* All pictures of a tab, replacing what was sent before. Copied. Sent just
 * before tetron_ui_page_text, for the same frame. */
void tetron_ui_page_media(tetron_ui*, uint32_t tab, tetron_media_rect const* rects, uint32_t count);

/* A context menu the page asked for (right click): what is under the mouse.
 * The UI decides what the menu offers. Strings are NULL when absent. */
enum tetron_menu_kind {
    TETRON_MENU_PAGE = 0,
    TETRON_MENU_LINK = 1,
    TETRON_MENU_IMAGE = 2,
    TETRON_MENU_MEDIA = 3,
};

enum tetron_menu_media_flag {
    TETRON_MENU_MEDIA_VIDEO = 1,
    TETRON_MENU_MEDIA_PLAYING = 2,
    TETRON_MENU_MEDIA_MUTED = 4,
    TETRON_MENU_MEDIA_CONTROLS = 8,
    TETRON_MENU_MEDIA_LOOPING = 16,
};

typedef struct {
    int32_t x, y;              /* where, page device pixels */
    uint32_t kind;             /* tetron_menu_kind */
    char const* link_url;      /* link under the mouse */
    char const* image_url;     /* image (or media) under the mouse */
    char const* selected_text; /* text selected on the page */
    bool editable;             /* right click in a text field */
    uint32_t media_flags;      /* tetron_menu_media_flag bits */
} tetron_context_menu;

void tetron_ui_context_menu(tetron_ui*, uint32_t tab, tetron_context_menu const*);

/* Tabs: the engine numbers them (never 0) and reports every tab it opens,
 * whether the UI asked for it or a page did (target=_blank, window.open), and
 * every tab it closes. Page messages with tab 0 go to the active tab. */
void tetron_ui_tab_opened(tetron_ui*, uint32_t tab, bool active);
void tetron_ui_tab_closed(tetron_ui*, uint32_t tab);
/* The active tab changed (after a close, or on request). */
void tetron_ui_tab_activated(tetron_ui*, uint32_t tab);

/* Find in page: the current match (from 0) and the count, or -1 while the
 * count is not known. The engine paints the current match's background
 * #ff00ff, so the UI can tell which match on screen it is; the UI marks the
 * matches itself, as page text is drawn as cells. */
void tetron_ui_find_result(tetron_ui*, uint32_t tab, uint32_t current, int32_t total);

/* A dialog of the page: alert(), confirm(), prompt() or a file upload. The
 * page waits until the UI answers with TETRON_MSG_DIALOG for the same tab.
 * Strings are copied; default_text is the prompt's starting answer, NULL for
 * the others. A file dialog's OK answer is the files' absolute paths, one
 * per line. */
enum tetron_dialog_kind {
    TETRON_DIALOG_ALERT = 0,
    TETRON_DIALOG_CONFIRM = 1,
    TETRON_DIALOG_PROMPT = 2,
    TETRON_DIALOG_FILE = 3,  /* <input type=file>: one file */
    TETRON_DIALOG_FILES = 4, /* <input type=file multiple>: one or more */
    /* A site asks for the camera or the microphone. default_text is a token
     * that comes back as the answer's text, so a late answer to a prompt that
     * is gone never counts for another one. The answer has b = this kind and
     * a = a tetron_permission_answer. */
    TETRON_DIALOG_PERMISSION = 5,
    /* Not a dialog: takes the tab's dialog away without an answer. */
    TETRON_DIALOG_NONE = 6,
    /* A site asks to see the screen: a choice of both sources, or one. Token
     * and answer as for TETRON_DIALOG_PERMISSION; a = the tetron_screen_source
     * to share, 0 not now. */
    TETRON_DIALOG_SHARE = 7,
    TETRON_DIALOG_SHARE_TETRON_WM = 8,
    TETRON_DIALOG_SHARE_SCREEN = 9,
    /* Not from the page: its process ended. a = 1 loads the page again. */
    TETRON_DIALOG_CRASHED = 10,
};

enum tetron_permission_answer {
    TETRON_PERMISSION_NOT_NOW = 0,
    TETRON_PERMISSION_ONCE = 1,
    TETRON_PERMISSION_ALWAYS = 2,
    TETRON_PERMISSION_BLOCK = 3,
};

void tetron_ui_dialog(tetron_ui*, uint32_t tab, uint32_t kind, char const* message, char const* default_text);

/* A <select> was opened: its list, in order. A group is a heading item
 * (TETRON_SELECT_GROUP) followed by its options (TETRON_SELECT_IN_GROUP).
 * The UI answers with TETRON_MSG_SELECT. Strings are copied. */
enum tetron_select_flag {
    TETRON_SELECT_SELECTED = 1,
    TETRON_SELECT_DISABLED = 2,
    TETRON_SELECT_GROUP = 4,
    TETRON_SELECT_SEPARATOR = 8,
    TETRON_SELECT_IN_GROUP = 16,
};

typedef struct {
    char const* label;
    uint32_t id;    /* the answer for an option */
    uint32_t flags; /* tetron_select_flag bits */
} tetron_select_item;

/* x, y: page device pixels below the <select> box, where the list opens. */
void tetron_ui_select(tetron_ui*, uint32_t tab, int32_t x, int32_t y, tetron_select_item const* items, uint32_t count);

/* A short message for the status line (errors, downloads, screenshots). */
void tetron_ui_notice(tetron_ui*, char const* text);

/* One suggestion under the address field. */
enum tetron_suggestion_flag {
    TETRON_SUGGESTION_SEARCH = 1, /* a search for text, not a page */
};
typedef struct {
    char const* text;   /* what the field takes and navigates to */
    char const* line;   /* shown: a page title, an address, or the search */
    char const* detail; /* shown muted after it: the address, or the search engine */
    uint32_t flags;     /* tetron_suggestion_flag */
} tetron_suggestion;

/* The ranked suggestions for TETRON_MSG_SUGGEST query `query` (its a); may
 * come more than once per query, each list replacing the last. */
void tetron_ui_suggestions(tetron_ui*, uint32_t query, tetron_suggestion const* items, uint32_t count);

/* The engine profile the user chose (--profile, $TETRON_LADYBIRD_PROFILE):
 * a Ladybird profile name, or NULL for a temporary one (--private). Valid
 * for the life of the UI. */
char const* tetron_ui_engine_profile(tetron_ui*);

/* The search engine chosen in about:settings: its name and query URL with
 * %s for the words, or NULLs for none. Sent at start and on each change. */
void tetron_ui_search_engine(tetron_ui*, char const* name, char const* query_url);

/* The page source (TETRON_MSG_SOURCE), or NULL when there is none. */
void tetron_ui_source(tetron_ui*, uint32_t tab, char const* text);

/* Text the page copied (Ctrl+C on a selection, or a script): the UI puts it on
 * the terminal's clipboard with OSC 52. */
void tetron_ui_copy(tetron_ui*, char const* text);

#ifdef __cplusplus
}
#endif
