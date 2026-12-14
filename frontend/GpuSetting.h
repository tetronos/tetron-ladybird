/*
 * GpuSetting: GPU painting and which GPU, off unless the user turns it on.
 * The choice is in about:settings (Advanced): "off", "auto" (the integrated
 * GPU if there is one) or one GPU by PCI address. It is kept in
 * <config>/tetron-ladybird/gpu and read when the program starts.
 * TETRON_LADYBIRD_GPU=0, 1 or a PCI address overrides it.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#pragma once

#include <AK/Optional.h>
#include <AK/String.h>
#include <AK/StringView.h>
#include <LibGfx/GpuDeviceIdentity.h>

namespace Tetron::GpuSetting {

// At start, before the application exists: whether this run paints on a GPU.
bool start();

// The GPU chosen for this run; empty leaves the choice to the engine.
Optional<Gfx::GpuDeviceIdentity> device();

// The script that adds the setting to about:settings.
String settings_script();

// The script that says there what the engine paints on: the GPU the
// Compositor reported, or none.
String state_script(Optional<Gfx::GpuDeviceIdentity> const&);

// The setting tells the program its new value with alert(); true when
// `message` is that, and the choice has been saved.
bool save_from_message(StringView message);

}
