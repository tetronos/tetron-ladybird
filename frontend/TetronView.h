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
#include <LibWebView/HeadlessWebView.h>

#include "tetron_ui.h"

namespace Tetron {

class TetronView final : public WebView::HeadlessWebView {
public:
    static NonnullOwnPtr<TetronView> create(Core::AnonymousBuffer theme, tetron_ui* ui);

    // Act on one message from the UI.
    void handle_message(tetron_msg const&);

private:
    TetronView(Core::AnonymousBuffer theme, Web::DevicePixelSize viewport_size, tetron_ui* ui);

    // ^ViewImplementation: the Compositor presented a new frame.
    virtual void did_accept_presented_backing_store(i32 bitmap_id, Gfx::IntRect damage_rect) override;

    void send_frame();
    void send_bitmap(Gfx::Bitmap const&);
    void request_snapshot();
    void send_page_state();
    void apply_cell_fonts();
    void apply_viewport();

    // Page text comes from the accessibility tree: every text leaf with the
    // position and color of each character. Asked for after a load and after
    // input that may scroll (debounced), and kept current with deltas.
    void schedule_text_request();
    void send_text();

    tetron_ui* m_ui { nullptr };
    bool m_frame_scheduled { false };
    // Frame snapshots from the Compositor, when frames are GPU memory: one in
    // flight at a time, and another after it if newer frames came meanwhile.
    bool m_snapshot_in_flight { false };
    bool m_snapshot_wanted { false };
    bool m_loading { false };
    ByteString m_title;
    WebView::AccessibilityTreeManager m_tree;
    bool m_whole_tree_pending { false };
    RefPtr<Core::Timer> m_text_request_timer;
};

}
