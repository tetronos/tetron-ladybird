#!/bin/sh
# Build the tetron-ladybird release files for linux-ARCH into dist/, ARCH being
# the build machine's Debian architecture (amd64 or arm64):
#
#   tetron-ladybird.linux-ARCH.zip (+ .sha256)  the program tree, runs from any folder
#   tetron-ladybird_<version>-1_ARCH.deb (+ .sha256)  installs to /usr/lib/tetron-ladybird
#
# Why a trimmed tree: build/ladybird-prefix is about 625 MB because it also
# holds Qt, the Ladybird Qt browser, headers and CMake files. The release takes
# only tetron-ladybird, Ladybird's helper processes (libexec) and the resources
# (share/Lagom), plus the bundled libraries those programs load (found with
# ldd), all stripped. Libraries the system has (glibc, PulseAudio, Vulkan,
# X11) come from apt as Depends in packaging/deb.toml.
#
# The tree keeps the prefix layout (bin, libexec, lib, share) because Ladybird
# finds its helpers and resources relative to the real program path, and every
# program carries the RUNPATH $ORIGIN:$ORIGIN/../lib.
#
# Steps: Rust tests, frontend build (scripts/build.sh), staging in the build
# container, zip, then the .deb with mkdeb from tetron-packaging (path in
# $MKDEB, default ../tetron-packaging/mkdeb.py) on the host.
#
# Usage: scripts/release-tetron-ladybird.sh   (needs scripts/ladybird-build.sh done once)
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ui/Cargo.toml | head -1)
mkdeb=${MKDEB:-$root/../tetron-packaging/mkdeb.py}
[ -f "$mkdeb" ] || { echo "mkdeb.py not found at $mkdeb (set MKDEB)" >&2; exit 1; }
# Architecture of the build container (the same as the machine), and the vcpkg
# triplet Ladybird was built with (x64-linux-dynamic, arm64-linux-dynamic).
arch=$(scripts/docker-shell.sh dpkg --print-architecture </dev/null | tr -d '\r')
triplet=$(sed -n 's/^VCPKG_TARGET_TRIPLET:STRING=//p' ladybird/Build/release/CMakeCache.txt)
[ -n "$triplet" ] || { echo "no VCPKG_TARGET_TRIPLET in ladybird/Build/release/CMakeCache.txt" >&2; exit 1; }
echo "tetron-ladybird $version linux-$arch ($triplet)"

# Tests first, then the binary into the prefix.
scripts/docker-shell.sh sh -euc "cd ui && cargo test --release --quiet"
scripts/build.sh

rm -rf dist
mkdir -p dist
# Staging runs in the build container: same OS as the build, so ldd resolves
# the bundled libraries the way they resolve at run time.
scripts/docker-shell.sh sh -euc '
    prefix=/src/build/ladybird-prefix
    tree=/src/dist/tetron-ladybird
    mkdir -p $tree/bin $tree/libexec $tree/lib $tree/share
    # The programs: the browser and every helper executable in libexec
    # (shared libraries there are picked up below only when something loads them).
    progs=bin/tetron-ladybird
    for f in $prefix/libexec/*; do
        # ladybird-camera: camera capture for video calls, of no use in a
        # terminal, and the only program that needs PipeWire.
        case $f in *.so*|*/ladybird-camera) continue ;; esac
        [ -x "$f" ] && progs="$progs libexec/${f##*/}"
    done
    for p in $progs; do cp -L $prefix/$p $tree/$p; done
    # Libraries loaded with dlopen, which ldd can not see: the bundled FFmpeg
    # (libavcodec-ladybird, libavutil-ladybird in lib), opened by
    # LibMediaCodecs. Each ships under its soname, and its own libraries join
    # the ldd pass below.
    for f in $prefix/lib/lib*-ladybird.so*; do
        [ -L "$f" ] && continue
        soname=$(readelf -d "$f" | sed -n "s/.*(SONAME).*\[\(.*\)\]/\1/p")
        cp -L "$f" "$tree/lib/${soname:-${f##*/}}"
        progs="$progs lib/${soname:-${f##*/}}"
    done
    # Bundled libraries: every ldd result inside the prefix, copied under its
    # soname (the name the loader asks for) into the same folder it came from.
    # cp -L follows the soname symlink, so the tree has no symlinks.
    for p in $progs; do ldd $prefix/$p; done | awk "/=> \/src\/build\/ladybird-prefix\// {print \$3}" | sort -u |
    while read -r lib; do
        dir=$(basename $(dirname $lib))
        soname=$(basename $lib)
        cp -L $lib $tree/$dir/$soname
    done
    # A library that ldd could not resolve would fail at run time: stop here.
    if for p in $progs; do ldd $prefix/$p; done | grep "not found"; then exit 1; fi
    # Resources: fonts, icons, the internal pages (share/Lagom).
    cp -rL $prefix/share/Lagom $tree/share/
    # Strip symbols: the prefix is a RelWithDebInfo build.
    find $tree -type f \( -path "*/bin/*" -o -path "*/libexec/*" -o -name "*.so*" \) -exec llvm-strip-22 --strip-unneeded {} +
    # The video player script (mpv with yt-dlp), beside the binary; after
    # the strip, which takes only object files.
    cp packaging/tetron-ladybird-play $tree/bin/
    chmod -R u+w,go-w $tree
'
# Licenses: tetron-ladybird (BSD-3-Clause, with code from Carbonyl), Ladybird
# (BSD-2-Clause) and every third-party library vcpkg built (ffmpeg, curl, ...).
# They ship in the tree and the .deb copyright file holds the first two.
lic=dist/tetron-ladybird/share/doc/licenses
mkdir -p $lic/third-party
cp license.md $lic/tetron-ladybird.md
cp ladybird/LICENSE $lic/ladybird.txt
for f in ladybird/Build/release/vcpkg_installed/$triplet/share/*/copyright; do
    port=$(basename "$(dirname "$f")")
    cp "$f" "$lic/third-party/$port.txt"
done
{ echo "tetron-ladybird"; echo; cat license.md; echo; echo "Ladybird (https://ladybird.org)"; echo; cat ladybird/LICENSE
  echo; echo "Third-party library licenses: /usr/lib/tetron-ladybird/share/doc/licenses/third-party/"; } > dist/copyright

# The zip: unpack anywhere and run tetron-ladybird/bin/tetron-ladybird.
zip=tetron-ladybird.linux-$arch.zip
(cd dist && zip -qr $zip tetron-ladybird && sha256sum $zip > $zip.sha256)

# The .deb. mkdeb reads the architecture and the glibc version from the binary.
python3 "$mkdeb" build --deb-toml packaging/deb.toml --binary dist/tetron-ladybird/bin/tetron-ladybird \
    --version "$version" --out dist
du -sh dist/tetron-ladybird; ls -l dist
