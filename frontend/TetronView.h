/*
 * TetronView: one browser tab as Ladybird sees it. A HeadlessWebView (no
 * window) whose frames, page state and input go to and from the terminal UI
 * through tetron_ui.h. Modelled on Ladybird's own LibWebView/TerminalWebView,
 * so a Ladybird update that changes these calls shows the fix in that file.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <LibCore/Timer.h>
#include <LibWebView/AccessibilityTreeManager.h>
#include <LibWebCommon/WebView/Debugger.h>
#include <LibWebView/HeadlessWebView.h>

#include "tetron_ui.h"

namespace Tetron {

class Browser;

class TetronView final : public WebView::HeadlessWebView {
public:
    static NonnullOwnPtr<TetronView> create(Core::AnonymousBuffer theme, Browser&, u32 id, Optional<WebView::CanonicalTraversable&> traversable = {});

    // Act on one message from the UI.
    void handle_message(tetron_msg const&);

    // The active tab is visible to the page and sends pixels and text.
    void set_active(bool);
    u32 id() const { return m_id; }
    // An image this tab opens starts at its full size, not fitted to the window.
    void show_image_full_size() { m_image_full_size = true; }

private:
    TetronView(Core::AnonymousBuffer theme, Web::DevicePixelSize viewport_size, Browser&, u32 id);

    // ^ViewImplementation: the Compositor presented a new frame.
    virtual void did_accept_presented_backing_store(i32 bitmap_id, Gfx::IntRect damage_rect) override;
    // ^ViewImplementation: right click on the page.
    virtual void did_request_context_menu(WebView::ContextMenuRequest) override;
    // ^ViewImplementation: browsing history (History.h).
    virtual void did_visit_page(URL::URL const&, Optional<String> const& title, WebView::HistoryVisitTransition) override;
    virtual void did_change_visited_page_title(URL::URL const&, String const& title) override;

    void send_frame();
    void take_bitmap(Gfx::Bitmap const&);
    void request_snapshot();
    void request_text_for_frame();
    void deliver_frame();
    void send_page_state();
    void apply_cell_fonts();
    void apply_placeholder_names();
    void apply_mark_styles();
    void apply_image_view();
    bool take_image_view(WebView::DebuggerValue const&);
    void apply_viewport();
    double page_zoom(double ratio) const;
    void take_page_screenshot();
    void offer_reload_after_crash();
    void show_dialog(u32 kind, ByteString const& message, char const* default_text);
    // Camera, microphone and notification prompts (TETRON_DIALOG_PERMISSION).
    void request_permission(WebView::PermissionPromptRequest const&, WebView::PermissionPromptCallback);
    void show_next_permission_prompt();
    void answer_permission(i32 answer, StringView token);
    // The tetron-wm desktop for the page (ScreenShare.h).
    void request_screen();
    void answer_screen(i32 answer, StringView token);
    void receive_screen(tetron_msg const&);
    void push_screen();
    bool take_screen_state(WebView::DebuggerValue const&);
    void stop_screen();
    void send_capture();
    void open_select(Gfx::IntPoint, Vector<Web::HTML::SelectItem> const&);

    // Page text comes from the accessibility tree: every text leaf with the
    // position and color of each character. Asked for after a load and after
    // input that may scroll (debounced), and kept current with deltas.
    void schedule_text_request();
    void send_text();

    // Device pixels per terminal cell (2 x 4, or more with Kitty graphics).
    struct CellPixels {
        int width;
        int height;
    };
    CellPixels cell_pixels() const;

    // Pictures (Kitty graphics): asked from the page with each frame's text.
    void request_media();
    void take_media(WebView::DebuggerValue const&);
    // File upload (TETRON_DIALOG_FILE, TETRON_DIALOG_FILES).
    void open_file_picker(Web::HTML::FileFilter const&, bool multiple);
    Vector<Web::HTML::SelectedFile> read_selected_files(StringView paths);
    // The page source for the pager (TETRON_MSG_SOURCE).
    void request_source();
    bool take_source(WebView::DebuggerValue const&);
    // Link labels (TETRON_MSG_LINKS, TETRON_MSG_LINK_CLICK).
    void request_links();
    void request_link_click(i32 index);
    bool take_links(WebView::DebuggerValue const&);
    // The start page's search box (TETRON_MSG_FOCUS_START): keys that came
    // since it was asked for, until the page says it has the cursor.
    void request_start_focus();
    bool take_start_focus(WebView::DebuggerValue const&);
    Optional<Vector<tetron_msg>> m_waiting_keys;
    void send_media();
    void deliver_when_ready();

    Browser& m_browser;
    tetron_ui* m_ui { nullptr };
    u32 m_id { 0 };
    bool m_active { false };
    bool m_frame_scheduled { false };
    // Frame snapshots from the Compositor, when frames are GPU memory: one in
    // flight at a time, and another after it if newer frames came meanwhile.
    bool m_snapshot_in_flight { false };
    bool m_snapshot_wanted { false };
    bool m_loading { false };
    // The dialog on screen is ours, not the page's: its page process ended.
    bool m_offers_reload { false };
    bool m_image_full_size { false };
    bool m_shows_image { false };
    // Page zoom in percent (TETRON_MSG_ZOOM).
    i32 m_zoom_percent { 100 };
    ByteString m_title;
    WebView::AccessibilityTreeManager m_tree;
    bool m_whole_tree_pending { false };
    RefPtr<Core::Timer> m_text_request_timer;

    // Frames and text go to the UI together, so text never sits over pixels
    // of another scroll position: a frame whose pixels changed waits here
    // until the text tree asked for after it arrives (or a timeout).
    struct Frame {
        Vector<u8> bgra;
        int width { 0 };
        int height { 0 };
    };
    Optional<Frame> m_newest_frame;   // changed, text not asked for yet
    Optional<Frame> m_waiting_frame;  // text asked for, sent with the answer
    u64 m_last_frame_hash { 0 };
    bool m_tree_in_flight { false };
    struct Media {
        i32 x, y, w, h; // CSS pixels, viewport
        u32 kind;
        u32 id;
    };
    Vector<Media> m_media;
    // Boxes drawn over the page (an open menu), in CSS pixels: the text under
    // them is not shown.
    Vector<Gfx::IntRect> m_covering_boxes;
    // Text fields and where their text starts, from the left, in CSS pixels.
    struct FieldInset {
        Gfx::IntRect bounds;
        int inset { 0 };
    };
    Vector<FieldInset> m_field_insets;
    bool m_media_in_flight { false };
    // Text and media are asked for again with a frame only when something on
    // the page may have moved (see mark_moving); until then a frame goes out
    // with the text and media held, so a playing video does not make the page
    // build its whole accessibility tree and run the media script per frame.
    void mark_moving(int ms = 600);
    static i64 now_ms();
    i64 m_sync_until { 0 };   // frames before this time are synced
    i64 m_last_sync { 0 };    // when text and media were last asked for
    RefPtr<Core::Timer> m_frame_timeout;
    // A screenshot paints at one device pixel per CSS pixel; meanwhile the
    // view's frames are of that size and do not go to the UI.
    bool m_screenshot_pending { false };
    // The dialog the page waits on (tetron_dialog_kind), until the UI answers.
    Optional<u32> m_dialog;
    // Prompts waiting for the user, the oldest first. The UI has one dialog
    // per tab, so they come up one by one, and after any dialog of the page.
    struct PermissionPrompt {
        u64 token { 0 };
        WebView::PermissionPromptRequest request;
        WebView::PermissionPromptCallback on_outcome;
    };
    Vector<PermissionPrompt> m_permission_prompts;
    u64 m_next_permission_token { 1 };
    bool m_camera_in_use { false };
    bool m_microphone_in_use { false };
    // A page asked for the desktop: the token of the prompt, 0 for none, and
    // the site it was. Shown after the prompts for camera and microphone.
    u64 m_screen_request { 0 };
    URL::Origin m_screen_origin { URL::Origin::create_opaque() };
    bool m_screen_shared { false };
    // Lines of the desktop for the page, while it still draws the last ones.
    Vector<ByteString> m_screen_lines;
    size_t m_screen_lines_size { 0 };
    bool m_screen_push_in_flight { false };
    RefPtr<Core::Timer> m_screen_check;
    // The image the last context menu was opened on and its type, so "Save
    // image" can name the file when the URL has no name or extension.
    ByteString m_menu_image_url;
    Optional<String> m_menu_image_mime_type;
    void save_to_downloads(URL::URL const&);
};

}
