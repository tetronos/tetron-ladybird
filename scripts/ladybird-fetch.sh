#!/bin/sh
# Fetch the Ladybird release named in ./ladybird.tag into ./ladybird.
#
# Why not a git submodule: Ladybird's Meta/ladybird.py reads a .git file as a
# worktree and then looks for its shared vcpkg build in the wrong place. A plain
# shallow clone has a .git directory and builds as upstream expects. To move to a
# new Ladybird release, change ladybird.tag and run this script again.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
tag=$(cat "$root/ladybird.tag")
dir=$root/ladybird
# Our changes to the engine (engine-patches/) come off before a checkout and go
# back on after it. A patch that no longer applies stops the build. They come off
# in reverse order, because a later one can change the lines of an earlier one.
for p in $(cd "$root" && ls -r engine-patches/*.patch); do
    p=$root/$p
    if [ -d "$dir/.git" ] && git -C "$dir" apply -R --check "$p" 2>/dev/null; then
        git -C "$dir" apply -R "$p"
    fi
done
if [ ! -d "$dir/.git" ]; then
    git -c advice.detachedHead=false clone -q --depth 1 --branch "$tag" https://github.com/LadybirdBrowser/ladybird.git "$dir"
else
    git -C "$dir" fetch -q --depth 1 origin tag "$tag"
    # The build adds the crates of markdown.patch to Cargo.lock, which would block
    # the checkout of another tag.
    if [ "$(git -C "$dir" rev-parse HEAD)" != "$(git -C "$dir" rev-parse "$tag^{commit}")" ]; then
        git -C "$dir" checkout -q -- Cargo.lock
    fi
    git -C "$dir" checkout -q "$tag"
fi
for p in "$root"/engine-patches/*.patch; do
    git -C "$dir" apply "$p"
done
echo "ladybird at $tag ($(git -C "$dir" rev-parse --short HEAD))"
