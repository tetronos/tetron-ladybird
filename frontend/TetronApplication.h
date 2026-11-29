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

    // One browser per terminal: a second tetron-ladybird must not hand its
    // URL to a browser running in another terminal.
    virtual bool should_coordinate_browser_process() const override { return false; }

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

private:
    void notice(StringView text) const
    {
        if (!m_ui)
            return;
        auto copy = ByteString { text };
        tetron_ui_notice(m_ui, copy.characters());
    }

    tetron_ui* m_ui { nullptr };
};

}
