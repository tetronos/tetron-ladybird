#!/bin/sh
# Build tetron-ladybird (Rust UI + C++ adapter) against the Ladybird installed
# by scripts/ladybird-build.sh, and install the binary into that prefix
# (build/ladybird-prefix), where it finds Ladybird's helper processes and
# resources. Linux builds in the build container, macOS natively.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
if [ "$(uname)" = Darwin ]; then
    run() { (cd "$root" && sh -euc "$1"); }
    prefix=$root/build/ladybird-prefix
else
    run() { "$root/scripts/docker-shell.sh" sh -euc "$1"; }
    prefix=/src/build/ladybird-prefix
fi
run "
    cmake -S . -B build/tetron -G Ninja -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_PREFIX_PATH=$prefix \
        -DCMAKE_INSTALL_PREFIX=$prefix
    cmake --build build/tetron
    cmake --install build/tetron
"
