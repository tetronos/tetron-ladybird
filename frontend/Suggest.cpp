/*
 * Suggest: see Suggest.h. The remote request follows Ladybird's
 * Services/Hub/ConnectionFromUI.cpp (fetch_search_suggestions).
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <LibCore/EventLoop.h>
#include <LibHTTP/HeaderList.h>
#include <LibRequests/Request.h>
#include <LibRequests/RequestClient.h>
#include <LibWebCommon/Loader/UserAgent.h>
#include <LibWebView/Application.h>
#include <LibWebView/Autocomplete.h>
#include <LibWebView/AutocompleteService.h>
#include <LibWebView/SearchEngine.h>

#include "History.h"
#include "Suggest.h"

namespace Tetron::Suggest {

class Host final : public WebView::AutocompleteHost {
public:
    AK_ALLOC_WITH_KMALLOC;

    explicit Host(Optional<ByteString> history_directory)
        : m_service(Core::EventLoop::current(), move(history_directory))
    {
    }

    virtual WebView::AutocompleteService& autocomplete_service() override { return m_service; }
    virtual WebView::Settings& autocomplete_settings() override { return WebView::Application::settings(); }
    virtual void resolve_external_url_handler(URL::URL const& url, WebView::ExternalURLHandlerCallback callback) const override
    {
        WebView::Application::the().resolve_external_url_handler(url, move(callback));
    }

    // The search engine's suggestions for the query, one request at a time.
    virtual Function<void()> fetch_remote_suggestions(WebView::SearchEngine const& engine, String const& query, WebView::IsPrivate is_private, Function<void(RemoteResponse)> on_response) override
    {
        auto url = engine.suggestions_url_for_query(query);
        RefPtr<Requests::Request> request;
        if (url.has_value()) {
            if (auto client = WebView::Application::request_server_client(is_private); !client.is_error()) {
                auto headers = HTTP::HeaderList::create();
                headers->set({ "User-Agent"sv, Web::default_user_agent });
                request = client.value()->start_request("GET"sv, *url, HTTP::Cookie::SameSiteContext::same_site(), *headers);
            }
        }
        if (!request) {
            Core::deferred_invoke([on_response = move(on_response)] {
                RemoteResponse response;
                response.had_network_error = true;
                on_response(move(response));
            });
            return [] { };
        }
        auto id = ++m_next_request;
        request->set_buffered_request_finished_callback(
            [this, id, on_response = move(on_response)](u64, Requests::RequestTimingInfo const&, Optional<Requests::NetworkError> const& error,
                NonnullRefPtr<HTTP::HeaderList> headers, Optional<u32> code, Optional<String>, Requests::CacheState, Core::ImmutableBytes body) {
                RemoteResponse response;
                response.had_network_error = error.has_value();
                response.response_code = code;
                if (auto type = headers->get("Content-Type"sv); type.has_value())
                    response.content_type = ByteString { *type };
                response.body = MUST(ByteBuffer::copy(body.bytes()));
                on_response(move(response));
                // A request can not be destroyed from inside its own callback.
                Core::deferred_invoke([this, id] { m_requests.remove(id); });
            });
        m_requests.set(id, request.release_nonnull());
        return [this, id] {
            if (auto request = m_requests.take(id); request.has_value())
                (*request)->stop();
        };
    }

private:
    WebView::AutocompleteService m_service;
    HashMap<u64, NonnullRefPtr<Requests::Request>> m_requests;
    u64 m_next_request { 0 };
};

static tetron_ui* s_ui;
static OwnPtr<Host> s_host;
static OwnPtr<WebView::Autocomplete> s_autocomplete;

// One row for the UI: what to go to, the line shown, and a muted detail.
static void send(WebView::AutocompleteQueryID id, Vector<WebView::AutocompleteSuggestion> const& rows)
{
    using Source = WebView::AutocompleteSuggestionSource;
    // The strings live until the UI has copied them (ByteString data does
    // not move with the vector).
    Vector<ByteString> strings;
    Vector<tetron_suggestion> items;
    for (auto const& row : rows) {
        // Choosing a search engine needs a settings page the omnibox opens; not offered here.
        if (row.source == Source::ChooseSearchEngine)
            continue;
        bool search = row.source == Source::Search;
        auto display = WebView::autocomplete_suggestion_display_text(row);
        auto title = row.title.value_or(String {});
        // A search shows what it searches for, then where; a page its title, then its address.
        String line = search || title.is_empty() ? display : title;
        String detail = search ? row.subtitle.value_or(String {}) : (title.is_empty() ? String {} : display);
        strings.append(row.text.to_byte_string());
        strings.append(line.to_byte_string());
        strings.append(detail.to_byte_string());
        auto n = strings.size();
        items.append({ strings[n - 3].characters(), strings[n - 2].characters(), strings[n - 1].characters(), search ? TETRON_SUGGESTION_SEARCH : 0u });
    }
    tetron_ui_suggestions(s_ui, static_cast<uint32_t>(id), items.data(), items.size());
}

void start(tetron_ui* ui)
{
    s_ui = ui;
    s_host = make<Host>(History::database_directory());
    s_autocomplete = make<WebView::Autocomplete>(*s_host, WebView::IsPrivate::No);
    s_autocomplete->on_autocomplete_query_complete = [](WebView::AutocompleteQueryID id, Vector<WebView::AutocompleteSuggestion> rows, WebView::AutocompleteResultKind) {
        send(id, rows);
    };
}

void query(tetron_msg const& msg)
{
    if (!s_autocomplete)
        return;
    auto text = StringView { msg.text ? msg.text : "", msg.text ? strlen(msg.text) : 0 };
    if (text.is_whitespace()) {
        s_autocomplete->cancel_pending_query();
        return;
    }
    s_autocomplete->query_autocomplete_engine(static_cast<u32>(msg.a), MUST(String::from_utf8(text)));
}

}
