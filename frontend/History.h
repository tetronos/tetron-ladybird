/*
 * History: the browsing history of tetron-ladybird. Ladybird's engine reports
 * visits to the view; keeping them is the browser UI's job, as is answering
 * the about:history page. Ladybird's Qt UI does both in Application,
 * RemoteView and HistoryPage; this is the same, without a window.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <LibWebView/Forward.h>

namespace Tetron::History {

// Open the history database in the profile (or keep history in memory when
// Ladybird runs without its SQL database) and answer about:history.
void start();

// The store, or null before start().
WebView::HistoryStore* store();

}
