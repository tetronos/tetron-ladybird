/*
 * Browser: the tabs. Owns one TetronView per tab, knows the active one, and
 * routes UI messages by tab id. Only the active tab is visible to Ladybird
 * (and sends pixels and text); every tab reports its page state, so the tab
 * strip can show titles.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <AK/HashMap.h>
#include <AK/NonnullOwnPtr.h>
#include <LibCore/AnonymousBuffer.h>
#include <LibURL/URL.h>
#include <LibWebView/Forward.h>

#include "tetron_ui.h"

namespace Tetron {

class TetronView;

class Browser {
public:
    Browser(Core::AnonymousBuffer theme, tetron_ui* ui);
    ~Browser();

    // A new tab, loading `url` when given, or showing `traversable` (a page
    // opened by another page: target=_blank, window.open).
    TetronView& create_tab(Optional<URL::URL> const& url, bool activate, Optional<WebView::CanonicalTraversable&> traversable = {});
    void close_tab(u32 id);
    void activate_tab(u32 id);
    void activate_view(WebView::ViewImplementation const&);

    void handle_message(tetron_msg const&);

    tetron_ui* ui() const { return m_ui; }

private:
    TetronView* tab(u32 id);

    Core::AnonymousBuffer m_theme;
    tetron_ui* m_ui { nullptr };
    HashMap<u32, NonnullOwnPtr<TetronView>> m_tabs;
    Vector<u32> m_order;
    u32 m_active { 0 };
    u32 m_next_id { 1 };
};

}
