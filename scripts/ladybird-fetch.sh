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
# A patch can have changed since it was applied, or be gone, so a copy of each
# applied one is kept in the clone (.git/tetron-patches) and that one comes off.
# The current file is the second try: for a clone from before these copies, or a
# patch written again from changes made in the clone.
applied=$dir/.git/tetron-patches
if [ -d "$dir/.git" ]; then
    mkdir -p "$applied"
    for name in $( { ls "$applied"; ls "$root/engine-patches"; } | grep '\.patch$' | sort -ru); do
        for p in "$applied/$name" "$root/engine-patches/$name"; do
            if [ -f "$p" ] && git -C "$dir" apply -R --check "$p" 2>/dev/null; then
                git -C "$dir" apply -R "$p"
                break
            fi
        done
        rm -f "$applied/$name"
    done
fi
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
mkdir -p "$applied"
for p in "$root"/engine-patches/*.patch; do
    git -C "$dir" apply "$p"
    cp "$p" "$applied/"
done
echo "ladybird at $tag ($(git -C "$dir" rev-parse --short HEAD))"
