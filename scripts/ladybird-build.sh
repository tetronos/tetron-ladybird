#!/bin/sh
# Build the pinned Ladybird (./ladybird, see ladybird-fetch.sh) in the build container and
# install it, with its headers and CMake package, to ./build/ladybird-prefix.
#
# The tetron-ladybird frontend then links against that prefix with
# find_package(Lagom), so Ladybird is built once per tag and frontend changes
# rebuild in seconds. Usage: scripts/ladybird-build.sh [Release|Debug]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
preset=${1:-Release}
"$root/scripts/ladybird-fetch.sh"
exec "$root/scripts/docker-shell.sh" sh -euc "
    cd ladybird
    bdir=Build/\$(echo $preset | tr A-Z a-z)
    # Seed the CMake cache before ladybird.py reads it to pick vcpkg features:
    # LADYBIRD_BUILD_QT builds Qt 6.10 with vcpkg (Ubuntu 24.04 has 6.4, too old;
    # Ladybird needs Qt even though tetron-ladybird does not use its Qt UI, because
    # the helper services build under the same option). ENABLE_INSTALL_HEADERS
    # installs headers and LagomConfig.cmake for our out-of-tree frontend.
    # LADYBIRD_BASELINE_CPU_TARGET compiles for a common CPU (x86-64-v2,
    # armv8.2-a) instead of -march=native, so the release runs on other machines.
    mkdir -p \$bdir
    touch \$bdir/CMakeCache.txt
    for opt in LADYBIRD_BUILD_QT ENABLE_INSTALL_HEADERS LADYBIRD_BASELINE_CPU_TARGET; do
        # An existing OFF entry (cache from an older build) is replaced.
        sed -i \"/^\$opt:BOOL=/d\" \$bdir/CMakeCache.txt
        printf '%s:BOOL=ON\\n' \$opt >> \$bdir/CMakeCache.txt
    done
    # ladybird.py bootstraps vcpkg, builds third-party dependencies and configures
    # the preset build directory (Build/release), then builds everything.
    python3 Meta/ladybird.py build --preset $preset
    # Install libraries, helper processes, resources, headers and LagomConfig.cmake.
    cmake --install \$bdir --prefix /src/build/ladybird-prefix
"
