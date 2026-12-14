/*
 * GpuSetting: GPU painting, off unless the user turns it on. The switch is in
 * about:settings (Advanced); it is kept in <config>/tetron-ladybird/gpu and
 * read when the program starts. TETRON_LADYBIRD_GPU=1 or 0 overrides it.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <AK/Optional.h>
#include <AK/String.h>
#include <AK/StringView.h>

namespace Tetron::GpuSetting {

// At start: whether this run paints on the GPU (the environment, then the
// saved choice). The settings page reports it.
bool start();

// The script that adds the switch to about:settings.
String settings_script();

// The switch tells the program its new state with alert(); true when
// `message` is that, and the choice has been saved.
bool save_from_message(StringView message);

}
