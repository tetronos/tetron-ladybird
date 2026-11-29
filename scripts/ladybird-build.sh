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
    # ladybird.py bootstraps vcpkg, builds third-party dependencies and configures
    # the preset build directory (Build/release), then builds everything.
    python3 Meta/ladybird.py build --preset $preset
    # Turn on header installation for out-of-tree consumers, rebuild what changed,
    # and install libraries, helper processes, resources, headers and LagomConfig.cmake.
    bdir=Build/\$(echo $preset | tr A-Z a-z)
    cmake -S . -B \$bdir -DENABLE_INSTALL_HEADERS=ON
    cmake --build \$bdir
    cmake --install \$bdir --prefix /src/build/ladybird-prefix
"
