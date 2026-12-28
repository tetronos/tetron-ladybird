/*
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <LibCore/EventLoop.h>
#include <LibURL/Parser.h>
#include <LibWebView/SearchEngine.h>
#include <LibWebView/URL.h>
#include <LibWebView/Application.h>

#include "Browser.h"
#include "Suggest.h"
#include "TetronView.h"

namespace Tetron {

Browser::Browser(Core::AnonymousBuffer theme, tetron_ui* ui)
    : m_theme(move(theme))
    , m_ui(ui)
{
}

Browser::~Browser() = default;

TetronView* Browser::tab(u32 id)
{
    if (id == 0)
        id = m_active;
    auto it = m_tabs.find(id);
    return it == m_tabs.end() ? nullptr : it->value.ptr();
}

TetronView& Browser::create_tab(Optional<URL::URL> const& url, bool activate, Optional<WebView::CanonicalTraversable&> traversable)
{
    auto id = m_next_id++;
    auto view = TetronView::create(m_theme, *this, id, traversable);
    auto& ref = *view;
    m_tabs.set(id, move(view));
    m_order.append(id);
    tetron_ui_tab_opened(m_ui, id, activate);
    if (activate || m_active == 0)
        activate_tab(id);
    if (url.has_value())
        ref.load_from_browser_ui(*url);
    return ref;
}

void Browser::activate_tab(u32 id)
{
    if (!m_tabs.contains(id))
        return;
    if (auto* previous = tab(m_active); previous && m_active != id)
        previous->set_active(false);
    m_active = id;
    tetron_ui_tab_activated(m_ui, id);
    tab(id)->set_active(true);
}

void Browser::activate_view(WebView::ViewImplementation const& view)
{
    for (auto const& [id, tab] : m_tabs) {
        if (tab.ptr() == &view) {
            activate_tab(id);
            return;
        }
    }
}

void Browser::close_tab(u32 id)
{
    if (id == 0)
        id = m_active;
    if (!m_tabs.contains(id))
        return;
    auto index = m_order.find_first_index(id).value_or(0);
    m_order.remove(index);
    tetron_ui_tab_closed(m_ui, id);

    // The last tab closed: the browser ends, like a window closing.
    if (m_order.is_empty()) {
        Core::EventLoop::current().quit(0);
        return;
    }
    if (id == m_active) {
        m_active = 0;
        activate_tab(m_order[min(index, m_order.size() - 1)]);
    }
    // The view may be the one running this call (window.close()): delete it
    // once the event loop is back.
    auto view = m_tabs.take(id);
    Core::deferred_invoke([view = move(view)] mutable { view.clear(); });
}

void Browser::handle_message(tetron_msg const& msg)
{
    switch (msg.kind) {
    case TETRON_MSG_NEW_TAB: {
        Optional<URL::URL> url;
        if (msg.text && *msg.text)
            url = WebView::sanitize_url(StringView { msg.text, strlen(msg.text) }, WebView::Application::settings().search_engine_settings().engine);
        auto& view = create_tab(url, msg.a != 1);
        if (msg.a == 2)
            view.show_image_full_size();
        return;
    }
    case TETRON_MSG_CLOSE_TAB:
        close_tab(msg.tab);
        return;
    case TETRON_MSG_ACTIVATE_TAB:
        activate_tab(msg.tab);
        return;
    case TETRON_MSG_SEARCH: {
        // Always a search, even for text that looks like an address
        // ("example.com"): the chosen engine, else DuckDuckGo.
        if (!msg.text || !*msg.text)
            return;
        auto engine = WebView::Application::settings().search_engine_settings().engine;
        if (!engine.has_value()) {
            for (auto const& builtin : WebView::builtin_search_engines()) {
                if (builtin.name == "DuckDuckGo"sv)
                    engine = builtin;
            }
        }
        if (!engine.has_value())
            return;
        auto url = URL::Parser::basic_parse(engine->format_search_query_for_navigation(StringView { msg.text, strlen(msg.text) }));
        if (url.has_value())
            create_tab(url.release_value(), true);
        return;
    }
    case TETRON_MSG_SUGGEST:
        Suggest::query(msg);
        return;
    case TETRON_MSG_RESIZE:
        // Every tab has the terminal's size.
        for (auto& [id, view] : m_tabs)
            view->handle_message(msg);
        return;
    default:
        if (auto* view = tab(msg.tab))
            view->handle_message(msg);
    }
}

}
