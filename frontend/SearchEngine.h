/*
 * SearchEngine: the default search engine, and the UI kept told of the one
 * chosen in about:settings (the start page's search form follows it).
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include "tetron_ui.h"

namespace Tetron::SearchEngine {

// After the application exists: choose DuckDuckGo when the profile's settings
// have never had a search engine entry, and tell the UI now and on changes.
void start(tetron_ui*);

}
