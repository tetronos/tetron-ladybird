/*
 * Suggest: suggestions under the address field while the user types. Pages
 * from history, browser pages and the search engine's suggestions, ranked by
 * Ladybird's own omnibox (LibWebView/Autocomplete); this supplies what that
 * needs from a browser UI and sends the rows to the terminal UI.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include "tetron_ui.h"

namespace Tetron::Suggest {

// After History::start(): the omnibox reads the history database.
void start(tetron_ui*);

// TETRON_MSG_SUGGEST: a = query id, text = what is typed (empty: stop).
void query(tetron_msg const&);

}
