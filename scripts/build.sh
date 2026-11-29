#!/bin/sh
# Build tetron-ladybird (Rust UI + C++ adapter) in the build container against
# the Ladybird installed by scripts/ladybird-build.sh, and install the binary
# into that prefix (build/ladybird-prefix/bin/tetron-ladybird), where it finds
# Ladybird's helper processes and resources.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
exec "$root/scripts/docker-shell.sh" sh -euc "
    cmake -S . -B build/tetron -G Ninja -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_PREFIX_PATH=/src/build/ladybird-prefix \
        -DCMAKE_INSTALL_PREFIX=/src/build/ladybird-prefix
    cmake --build build/tetron
    cmake --install build/tetron
"
