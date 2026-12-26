/*
 * TetronApplication: the Ladybird application object of tetron-ladybird.
 * Profile, downloads and dialogs that Ladybird asks the browser UI about go
 * to the terminal UI instead of to a window.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <LibCore/Promise.h>
#include <LibWebView/Application.h>
#include <LibWebView/HistoryStore.h>
#include <LibWebView/NoOpNotificationBackend.h>
#include <LibWebView/WebContentPage.h>
#if !defined(AK_OS_MACOS)
#    include <LibWebView/NotificationBackendFreedesktop.h>
#endif

#include "ScreenShare.h"
#include "GpuSetting.h"
#include "Browser.h"
#include "History.h"
#include "TetronView.h"
#include "tetron_ui.h"

namespace Tetron {

class TetronApplication final : public WebView::Application {
    WEB_VIEW_APPLICATION(TetronApplication)

public:
    explicit TetronApplication(Optional<ByteString> ladybird_binary_path = {})
        : WebView::Application(move(ladybird_binary_path))
    {
    }

    void set_ui(tetron_ui* ui) { m_ui = ui; }
    void set_browser(Browser* browser) { m_browser = browser; }

    // Asked each time a page process is about to be launched, which is why it
    // is used here: there is no other notice of a new one.
    virtual bool should_capture_web_content_output() const override
    {
        if (tetron_ui_screen_available() & (TETRON_SCREEN_TETRON_WM | TETRON_SCREEN_WHOLE))
            ScreenShare::install_in_page_processes();
        return WebView::Application::should_capture_web_content_output();
    }

    // A blank tab for Ladybird to load a navigation into (a link opened with
    // a middle click or Ctrl+click goes this way).
    virtual Optional<WebView::ViewImplementation&> open_blank_new_tab(Web::HTML::ActivateTab activate, WebView::ViewImplementation const* = nullptr) const override
    {
        if (!m_browser)
            return {};
        return m_browser->create_tab({}, activate == Web::HTML::ActivateTab::Yes);
    }

    // Notifications of pages go to the desktop over D-Bus: tetron-wm or the
    // graphical desktop shows them. macOS shows only those of an application
    // it knows, which a program in a terminal is not.
    virtual NonnullOwnPtr<WebView::NotificationBackend> create_notification_backend() override
    {
#if defined(AK_OS_MACOS)
        return make<WebView::NoOpNotificationBackend>();
#else
        return make<WebView::NotificationBackendFreedesktop>();
#endif
    }

    // A click on a notification: its tab, or a new one when that is closed.
    virtual void focus_page_from_notification(WebView::WebContentPage& page) override
    {
        if (m_browser)
            m_browser->activate_view(page.view());
    }

    virtual void open_url_in_new_tab_from_notification(URL::URL const& url, Web::PageId, WebView::CanonicalTraversable*, WebView::IsPrivate) override
    {
        if (m_browser)
            m_browser->create_tab(url, true);
    }

    // Links opened in a new tab by URL: our tabs.
    virtual void open_url_in_new_tab(URL::URL const& url, Web::HTML::ActivateTab activate, WebView::ViewImplementation const* = nullptr) const override
    {
        if (m_browser)
            m_browser->create_tab(url, activate == Web::HTML::ActivateTab::Yes);
    }

    // One browser per terminal: a second tetron-ladybird must not hand its
    // URL to a browser running in another terminal.
    virtual bool should_coordinate_browser_process() const override { return false; }

    // The GPU chosen in about:settings; the Compositor paints on it.
    virtual Optional<Gfx::GpuDeviceIdentity> platform_presentation_gpu_device() const override { return GpuSetting::device(); }

    // The UI reads page pixels on the CPU. A GPU frame in a tiled layout can
    // not be mapped; a linear one can, so that is the only layout we accept.
    // (0 is DRM_FORMAT_MOD_LINEAR.)
    virtual Vector<u64> platform_presentation_drm_format_modifiers() const override { return { 0 }; }

    // Downloads go straight to the downloads directory, with a notice, rather
    // than a save dialog the terminal does not have.
    virtual NonnullRefPtr<Core::Promise<ByteString>> ask_user_for_download_path(ByteString const& file) const override
    {
        auto path = default_path_for_downloaded_file(file);
        if (path.is_error())
            return Core::Promise<ByteString>::rejected(path.release_error());
        return Core::Promise<ByteString>::resolved(path.value().string());
    }

    virtual void display_download_confirmation_dialog(StringView download_name, LexicalPath const& path) const override
    {
        notice(ByteString::formatted("{} saved to {}", download_name, path));
    }

    virtual void display_error_dialog(StringView error_message) const override
    {
        notice(error_message);
    }

    // The engine keeps its own clipboard; a copy also goes to the terminal's.
    virtual void insert_clipboard_item(Web::Clipboard::SystemClipboardItem item) override
    {
        if (m_ui) {
            for (auto const& entry : item.system_clipboard_representations) {
                if (entry.name == "text/plain"sv && entry.data.has<ByteString>()) {
                    tetron_ui_copy(m_ui, entry.data.get<ByteString>().characters());
                    break;
                }
            }
        }
        WebView::Application::insert_clipboard_item(move(item));
    }

    // Clear browsing data in about:settings: the history we keep goes too.
    virtual void did_clear_history_since(UnixDateTime since) const override
    {
        if (auto* history = History::store())
            history->remove_entries_accessed_since(since);
    }

private:
    void notice(StringView text) const
    {
        if (!m_ui)
            return;
        auto copy = ByteString { text };
        tetron_ui_notice(m_ui, copy.characters());
    }

    tetron_ui* m_ui { nullptr };
    Browser* m_browser { nullptr };
};

}
