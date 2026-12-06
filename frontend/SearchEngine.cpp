/*
 * SearchEngine: see SearchEngine.h.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/LexicalPath.h>
#include <LibCore/File.h>
#include <LibWebView/Application.h>
#include <LibWebView/SearchEngine.h>
#include <LibWebView/Settings.h>

#include "SearchEngine.h"

namespace Tetron::SearchEngine {

class Observer final : public WebView::SettingsObserver {
public:
    AK_ALLOC_WITH_KMALLOC;

    explicit Observer(tetron_ui* ui)
        : m_ui(ui)
    {
    }

    virtual void search_engine_settings_changed() override { send(); }

    void send()
    {
        auto const& engine = WebView::Application::settings().search_engine_settings().engine;
        if (!engine.has_value()) {
            tetron_ui_search_engine(m_ui, nullptr, nullptr);
            return;
        }
        auto name = engine->name.to_byte_string();
        auto url = engine->query_url.to_byte_string();
        tetron_ui_search_engine(m_ui, name.characters(), url.characters());
    }

private:
    tetron_ui* m_ui;
};

static OwnPtr<Observer> s_observer;

// Whether the profile's Settings.json has a searchEngine entry, even one
// that says none: a choice made in about:settings is kept, "None" included.
static bool has_search_engine_entry()
{
    auto path = LexicalPath::join(WebView::Application::profile().paths().config, "Settings.json"sv).string();
    auto file = Core::File::open(path, Core::File::OpenMode::Read);
    if (file.is_error())
        return false;
    auto contents = file.value()->read_until_eof();
    if (contents.is_error())
        return false;
    auto json = JsonValue::from_string(contents.value());
    return !json.is_error() && json.value().is_object() && json.value().as_object().has("searchEngine"sv);
}

void start(tetron_ui* ui)
{
    auto& settings = WebView::Application::settings();
    // Without an engine, words typed in the address field go nowhere. Ladybird
    // leaves the choice open; a terminal browser gets one that needs no
    // account. Suggestions stay off: they send each typed key to the engine.
    if (!settings.search_engine_settings().engine.has_value() && !has_search_engine_entry()) {
        for (auto const& engine : WebView::builtin_search_engines()) {
            if (engine.name == "DuckDuckGo"sv)
                settings.set_search_engine_settings({ .engine = engine, .suggestions = false });
        }
    }
    s_observer = make<Observer>(ui);
    s_observer->send();
}

}
