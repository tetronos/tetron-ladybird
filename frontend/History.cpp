/*
 * History: see History.h. The about:history answers follow Ladybird's
 * UI/Qt/HistoryPage.cpp (Copyright (c) 2026, Tim Flynn, BSD-2-Clause).
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <AK/Base64.h>
#include <AK/HashTable.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <LibDatabase/Database.h>
#include <LibURL/Parser.h>
#include <LibWebView/Application.h>
#include <LibWebView/FaviconStore.h>
#include <LibWebView/HistoryStore.h>
#include <LibWebView/WebUI.h>
#include <LibWebView/WebUI/ApplicationWebUI.h>

#include "History.h"

namespace Tetron::History {

static OwnPtr<WebView::FaviconStore> s_favicons;
static OwnPtr<WebView::HistoryStore> s_history;
// Open about:history pages (WebUI ids). A private page shows no history.
static HashTable<u64> s_pages;
static HashTable<u64> s_private_pages;

static Optional<ByteString> s_directory;

WebView::HistoryStore* store() { return s_history.ptr(); }
Optional<ByteString> database_directory() { return s_directory; }

// Favicons and history share the History database, as in Ladybird's Qt UI,
// so its file stays the same for both browsers. A database made by a newer
// Ladybird is left untouched: history is then kept in memory only.
static ErrorOr<bool> open_database(ByteString const& directory)
{
    auto database = TRY(Database::Database::create(directory, "History"sv));
    auto check = Database::MigrationMode::CheckOnly;
    if (TRY(WebView::FaviconStore::migrate_schema(database, check)) != Database::MigrationOutcome::Success
        || TRY(WebView::HistoryStore::migrate_schema(database, check)) != Database::MigrationOutcome::Success)
        return false;
    if (TRY(WebView::FaviconStore::migrate_schema(database)) != Database::MigrationOutcome::Success
        || TRY(WebView::HistoryStore::migrate_schema(database)) != Database::MigrationOutcome::Success)
        return false;
    s_favicons = TRY(WebView::FaviconStore::create(database));
    s_history = TRY(WebView::HistoryStore::create(database));
    s_directory = directory;
    return true;
}

static Optional<String> site_key(String const& url)
{
    auto parsed = URL::Parser::basic_parse(url);
    if (!parsed.has_value() || !parsed->host().has_value() || parsed->host()->is_empty_host())
        return {};
    if (auto domain = parsed->host()->registrable_domain(); domain.has_value())
        return domain.release_value();
    return MUST(String::from_utf8(parsed->serialized_host()));
}

static JsonObject serialize(WebView::HistoryEntry const& entry)
{
    String favicon;
    if (entry.favicon_png.has_value()) {
        if (auto encoded = encode_base64(entry.favicon_png->bytes()); !encoded.is_error())
            favicon = encoded.release_value();
    }
    JsonObject object;
    object.set("url"sv, entry.url);
    object.set("title"sv, entry.title.value_or(String {}));
    object.set("faviconBase64Png"sv, move(favicon));
    object.set("visitCount"sv, entry.visit_count);
    object.set("lastVisitedTime"sv, entry.last_visited_time.milliseconds_since_epoch());
    object.set("siteKey"sv, site_key(entry.url).value_or(String {}));
    return object;
}

// One page of entries, newest first, matching the page's search field.
static void load_entries(u64 id, JsonObject const& request)
{
    auto offset = request.get_integer<size_t>("offset"sv).value_or(0);
    auto limit = min(request.get_integer<size_t>("limit"sv).value_or(50), 100uz);
    auto query = request.get_string("query"sv).value_or(String {});

    Vector<WebView::HistoryEntry> entries;
    if (!s_private_pages.contains(id))
        entries = s_history->list_entries(query, offset, limit + 1);
    auto has_more = entries.size() > limit;
    if (has_more)
        entries.resize(limit);

    JsonArray list;
    for (auto const& entry : entries)
        list.must_append(serialize(entry));
    JsonObject result;
    result.set("requestId"sv, request.get_integer<i64>("requestId"sv).value_or(0));
    result.set("query"sv, query);
    result.set("offset"sv, offset);
    result.set("hasMore"sv, has_more);
    result.set("entries"sv, move(list));
    if (auto* page = WebView::ApplicationWebUI::find(id))
        page->send_to_page("loadHistoryEntries"_string, move(result));
}

static void received(u64 id, String const& name, JsonValue const& data)
{
    if (!s_pages.contains(id) || !data.is_object())
        return;
    auto const& object = data.as_object();
    if (name == "loadHistoryEntries"sv) {
        load_entries(id, object);
        return;
    }
    if (s_private_pages.contains(id))
        return;
    auto url = object.get_string("url"sv);
    auto parsed = url.has_value() ? URL::Parser::basic_parse(*url) : Optional<URL::URL> {};
    if (!parsed.has_value())
        return;
    // Bookmarks are the UI's own file, not Ladybird's store, so what was
    // typed to reach a page goes with it.
    if (name == "removeHistoryEntry"sv)
        s_history->remove_entry_for_url(*parsed);
    else if (name == "forgetHistorySite"sv)
        s_history->remove_entries_for_same_site(*parsed);
}

void start()
{
    auto& app = WebView::Application::the();
    auto created = [&]() -> ErrorOr<bool> {
        if (app.browser_options().disable_sql_database != WebView::DisableSQLDatabase::No)
            return false;
        return open_database(app.profile().paths().data);
    }();
    if (created.is_error())
        dbgln("tetron-ladybird: cannot open the History database: {}", created.error());
    if (created.is_error() || !created.value()) {
        s_favicons = WebView::FaviconStore::create();
        s_history = WebView::HistoryStore::create(*s_favicons);
    }

    WebView::WebUI::add_application_page("history"_string, "History"_string);
    WebView::ApplicationWebUI::set_callbacks({
        .on_open = [](u64 id, String const& host, WebView::IsPrivate is_private) {
            if (host != "history"sv)
                return;
            s_pages.set(id);
            if (is_private == WebView::IsPrivate::Yes)
                s_private_pages.set(id);
        },
        .on_message = [](u64 id, String name, JsonValue data) { received(id, name, data); },
        .on_close = [](u64 id) {
            s_pages.remove(id);
            s_private_pages.remove(id);
        },
    });
}

}
