#!/bin/sh
# Build the tetron-ladybird release file for macOS on Apple silicon into dist/:
#
#   tetron-ladybird.macos-arm64.tar.gz (+ .sha256)  the program tree, runs from any folder
#
# Layout: Ladybird on macOS finds its helper processes only in the program's
# own directory and its resources in ../Resources, as inside its app bundle.
# So the tree mirrors a bundle without being one:
#
#   tetron-ladybird/Contents/MacOS      tetron-ladybird, WebContent, RequestServer, ...
#   tetron-ladybird/Contents/lib        bundled libraries (@executable_path/../lib)
#   tetron-ladybird/Contents/Resources  fonts, icons, themes, internal pages
#   tetron-ladybird/bin/tetron-ladybird wrapper for PATH (symlinks resolved)
#
# Only what the programs load is taken from Ladybird's bundle (found with
# otool -L, following @rpath), not the Ladybird app, WebDriver or Qt. Every
# Mach-O file is stripped and then signed ad hoc: install_name_tool and strip
# break the linker's signature, and Apple silicon refuses unsigned code.
#
# Usage: scripts/release-tetron-ladybird-macos.sh   (needs scripts/ladybird-build.sh done once)
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -sm)" = "Darwin arm64" ] || { echo "run on macOS arm64" >&2; exit 1; }
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ui/Cargo.toml | head -1)
triplet=$(sed -n 's/^VCPKG_TARGET_TRIPLET:STRING=//p' ladybird/Build/release/CMakeCache.txt)
echo "tetron-ladybird $version macos-arm64 ($triplet)"

(cd ui && cargo test --release --quiet)
scripts/build.sh

src=build/ladybird-prefix/bundle/Ladybird.app/Contents
tree=dist/tetron-ladybird
# Programs and libraries are gathered and signed in flat folders first:
# codesign takes any .../Contents/MacOS path for an app bundle and refuses to
# sign a file there without an Info.plist. The signature lives in the file, so
# it survives the move into the tree.
stage=dist/stage
rm -rf dist
mkdir -p $stage/MacOS $stage/lib $tree/Contents $tree/bin

# The programs: the browser and every helper, not the Ladybird app or its
# WebDriver server.
for f in $src/MacOS/*; do
    case ${f##*/} in ladybird|ladybird-driver) continue ;; esac
    cp "$f" $stage/MacOS/
done
# Libraries loaded with dlopen, which otool can not see: the bundled FFmpeg
# (libavcodec-ladybird, libavutil-ladybird), opened by LibMediaCodecs.
for f in $src/lib/lib*-ladybird.*.dylib; do
    cp -L "$f" $stage/lib/
done
# Bundled libraries: every @rpath reference, copied under the name it is
# loaded by (cp -L follows the version symlink), until nothing new appears.
while :; do
    new=0
    for f in $stage/MacOS/* $stage/lib/*; do
        otool -L "$f" | sed -n 's|^[[:space:]]*@rpath/\([^ ]*\) .*|\1|p'
    done | sort -u > dist/needed
    while read -r name; do
        [ -e "$stage/lib/$name" ] && continue
        [ -e "$src/lib/$name" ] || { echo "missing library: $name" >&2; exit 1; }
        cp -L "$src/lib/$name" "$stage/lib/$name"
        new=1
    done < dist/needed
    [ $new = 0 ] && break
done
rm dist/needed
# Nothing may load from Homebrew or the build machine at run time.
if for f in $stage/MacOS/* $stage/lib/*; do otool -L "$f" | tail -n +2; done |
    grep -v -E '@rpath/|@executable_path/|@loader_path/|/usr/lib/|/System/Library/'; then
    echo "libraries outside the tree (above)" >&2; exit 1
fi

# Resources: fonts, icons, themes, the internal pages; not Qt's or the app icon.
cp -R $src/Resources $tree/Contents/
rm -f $tree/Contents/Resources/qt.conf $tree/Contents/Resources/app_icon.icns

# Strip local symbols, then sign every Mach-O file ad hoc.
for f in $stage/MacOS/* $stage/lib/*; do
    strip -x "$f" 2>/dev/null || true
    codesign --force --sign - "$f"
done
mv $stage/MacOS $stage/lib $tree/Contents/
rmdir $stage

cat > $tree/bin/tetron-ladybird <<'EOF'
#!/bin/sh
# Runs the browser from its tree, also through a symlink (Homebrew, ~/bin).
exec "$(dirname "$(realpath "$0")")/../Contents/MacOS/tetron-ladybird" "$@"
EOF
chmod 755 $tree/bin/tetron-ladybird

# Licenses: tetron-ladybird, Ladybird (BSD-2-Clause) and every third-party
# library vcpkg built.
lic=$tree/share/doc/licenses
mkdir -p $lic/third-party
cp license.md $lic/tetron-ladybird.md
cp ladybird/LICENSE $lic/ladybird.txt
for f in ladybird/Build/release/vcpkg_installed/$triplet/share/*/copyright; do
    port=$(basename "$(dirname "$f")")
    cp "$f" "$lic/third-party/$port.txt"
done
chmod -R u+w,go-w $tree

# The archive: unpack anywhere and run tetron-ladybird/bin/tetron-ladybird.
tgz=tetron-ladybird.macos-arm64.tar.gz
(cd dist && COPYFILE_DISABLE=1 tar -czf $tgz tetron-ladybird && shasum -a 256 $tgz > $tgz.sha256)

# Check: unpacked in a fresh folder, the program starts.
check=$(mktemp -d)
tar -xzf dist/$tgz -C "$check"
"$check/tetron-ladybird/bin/tetron-ladybird" --version
rm -rf "$check"
du -sh $tree dist/$tgz
