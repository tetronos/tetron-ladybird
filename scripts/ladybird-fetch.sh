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
if [ ! -d "$dir/.git" ]; then
    git -c advice.detachedHead=false clone -q --depth 1 --branch "$tag" https://github.com/LadybirdBrowser/ladybird.git "$dir"
else
    git -C "$dir" fetch -q --depth 1 origin tag "$tag"
    git -C "$dir" checkout -q "$tag"
fi
echo "ladybird at $tag ($(git -C "$dir" rev-parse --short HEAD))"
