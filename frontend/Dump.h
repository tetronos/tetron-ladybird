/*
 * --dump URL: print a page as text, after its scripts have run, and exit.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <LibMain/Main.h>

#include "tetron_ui.h"

namespace Tetron {

// The exit status. Makes its own Ladybird application; needs no terminal.
ErrorOr<int> dump_page(Main::Arguments const&, tetron_dump const&);

}
