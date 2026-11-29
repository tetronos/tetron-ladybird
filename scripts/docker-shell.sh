#!/bin/sh
# Run a command (default: a shell) in the build container.
#
# The repository is mounted at /src, and runs as the calling user so build files
# are not owned by root. ccache, vcpkg and cargo caches live under ~/.cache on the
# host so they survive container rebuilds and make later builds fast. RUSTUP_HOME
# is cached too, so the toolchain that rust-toolchain.toml asks for is downloaded once.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
image=tetron-ladybird-build
cache=${XDG_CACHE_HOME:-$HOME/.cache}/tetron-ladybird
mkdir -p "$cache/ccache" "$cache/vcpkg" "$cache/cargo-registry" "$cache/rustup"

# Build the image only when it is missing or the Dockerfile changed.
docker build -q -t "$image" "$root/docker" >/dev/null

# -t only when attached to a terminal, so the script also works in background jobs.
tty=; [ -t 0 ] && tty=-t
exec docker run --rm -i $tty \
    -u "$(id -u):$(id -g)" -e HOME=/tmp \
    -e CCACHE_DIR=/cache/ccache -e RUSTUP_HOME=/cache/rustup -e VCPKG_DEFAULT_BINARY_CACHE=/cache/vcpkg \
    -v "$cache:/cache" \
    -v "$cache/cargo-registry:/opt/cargo/registry" \
    -v "$root:/src" -w /src \
    "$image" "${@:-bash}"
