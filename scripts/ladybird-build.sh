#!/bin/sh
# Build the pinned Ladybird (./ladybird, see ladybird-fetch.sh) and install it,
# with its headers and CMake package, to ./build/ladybird-prefix. On Linux the
# build runs in the build container; on macOS it runs natively (Homebrew tools
# and the Command Line Tools, see readme), since there is no Linux container
# that builds for macOS.
#
# The tetron-ladybird frontend then links against that prefix with
# find_package(Lagom), so Ladybird is built once per tag and frontend changes
# rebuild in seconds. Usage: scripts/ladybird-build.sh [Release|Debug]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
preset=${1:-Release}
"$root/scripts/ladybird-fetch.sh"

# The prefix holds one Ladybird tag. Installing a new one over an old one keeps
# the old helper processes (upstream renames them), and a release would ship
# both: set an install of another tag aside (kept, never deleted).
tag=$(cat "$root/ladybird.tag")
host_prefix=$root/build/ladybird-prefix
if [ -d "$host_prefix" ] && [ "$(cat "$host_prefix/ladybird.tag" 2>/dev/null)" != "$tag" ]; then
    old=$(cat "$host_prefix/ladybird.tag" 2>/dev/null || echo untagged)
    mv "$host_prefix" "$host_prefix-$old-$(date +%Y%m%d-%H%M%S)"
fi

# CMake cache entries seeded before ladybird.py reads the cache to pick vcpkg
# features (an existing entry from an older build is replaced):
# - ENABLE_INSTALL_HEADERS installs headers and LagomConfig.cmake for our
#   out-of-tree frontend.
# - LADYBIRD_BASELINE_CPU_TARGET compiles for a common CPU (x86-64-v2,
#   armv8.2-a, apple-m1) instead of -march=native, so the release runs on
#   other machines.
# - Linux: LADYBIRD_BUILD_QT builds Qt 6.10 with vcpkg (Ubuntu 24.04 has 6.4,
#   too old); Ladybird needs Qt even though tetron-ladybird does not use its Qt
#   UI, because the helper services build under the same option.
# - macOS: no Qt (the helpers build without it there). The update check and
#   Sparkle are off: they update Ladybird's own app, and Sparkle needs the full
#   Xcode app to build.
if [ "$(uname)" = Darwin ]; then
    opts="ENABLE_INSTALL_HEADERS=ON LADYBIRD_BASELINE_CPU_TARGET=ON LADYBIRD_BUILD_QT=OFF LADYBIRD_ENABLE_UPDATE_CHECK=OFF LADYBIRD_ENABLE_SPARKLE=OFF"
    run() { (cd "$root" && sh -euc "$1"); }
    prefix=$root/build/ladybird-prefix
else
    opts="ENABLE_INSTALL_HEADERS=ON LADYBIRD_BASELINE_CPU_TARGET=ON LADYBIRD_BUILD_QT=ON"
    run() { "$root/scripts/docker-shell.sh" sh -euc "$1"; }
    prefix=/src/build/ladybird-prefix
fi
run "
    cd ladybird
    bdir=Build/\$(echo $preset | tr A-Z a-z)
    mkdir -p \$bdir
    touch \$bdir/CMakeCache.txt
    # The value is replaced in place: CMake needs an entry after each
    # //comment line, so deleting an entry would break the cache.
    for kv in $opts; do
        opt=\${kv%=*}
        if grep -q \"^\$opt:BOOL=\" \$bdir/CMakeCache.txt; then
            sed \"s/^\$opt:BOOL=.*/\$opt:BOOL=\${kv#*=}/\" \$bdir/CMakeCache.txt > \$bdir/CMakeCache.txt.new
            mv \$bdir/CMakeCache.txt.new \$bdir/CMakeCache.txt
        else
            printf '%s:BOOL=%s\\n' \$opt \${kv#*=} >> \$bdir/CMakeCache.txt
        fi
    done
    # A 'set(GN None)' left by an earlier build (arm64 Linux) makes the skia
    # port fail: dependencies are built before the file is written again.
    vars=Meta/CMake/vcpkg/user-variables.cmake
    if [ -f \$vars ]; then
        sed '/^set(GN None)\$/d' \$vars > \$vars.new
        mv \$vars.new \$vars
    fi
    # The toolchain of rust-toolchain.toml, installed once here: otherwise
    # parallel cargo calls in the build install it at the same time and break it.
    rustup toolchain install
    # Adds the crates of our patches to Cargo.lock before the build: its license
    # step (LICENSES.txt, about:licenses) wants the file complete (--locked).
    cargo metadata --format-version 1 > /dev/null
    # ladybird.py bootstraps vcpkg, builds third-party dependencies and configures
    # the preset build directory (Build/release), then builds everything.
    python3 Meta/ladybird.py build --preset $preset
    # Install libraries, helper processes, resources, headers and LagomConfig.cmake.
    cmake --install \$bdir --prefix $prefix
    cp ../ladybird.tag $prefix/ladybird.tag
"
