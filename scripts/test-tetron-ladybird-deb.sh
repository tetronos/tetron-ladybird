#!/bin/sh
# Install the release .deb in a clean debian:trixie container and check that
# the browser really runs there, beyond the --version smoke test of mkdeb:
#   1. apt resolves the Depends of packaging/deb.toml
#   2. every program and bundled library (also those loaded with dlopen) finds all its libraries (ldd, no "not found")
#   3. the browser opens a local page in a pseudo terminal (script(1)) and the
#      page text appears in its output, so WebContent, RequestServer and the
#      fonts work.
# Usage: scripts/test-tetron-ladybird-deb.sh [dist/tetron-ladybird_*.deb]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
# Default: the .deb for this machine's architecture (the container runs natively).
case $(uname -m) in aarch64|arm64) arch=arm64 ;; *) arch=amd64 ;; esac
deb=${1:-$(ls "$root"/dist/tetron-ladybird_*_$arch.deb | tail -1)}
# The image for the .deb's architecture: a debian:trixie pulled for another
# architecture earlier would otherwise be used and have no matching libc6.
arch=${deb##*_}; arch=${arch%.deb}
exec docker run --rm -i --platform linux/$arch --pull missing -v "$(cd "$(dirname "$deb")" && pwd)/$(basename "$deb"):/t.deb:ro" debian:trixie sh -euc '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq >/dev/null
    apt-get install -y -qq --no-install-recommends /t.deb bsdextrautils procps >/dev/null
    echo "ok   apt install"
    tetron-ladybird --version
    missing=$(for f in /usr/lib/tetron-ladybird/bin/* /usr/lib/tetron-ladybird/libexec/* /usr/lib/tetron-ladybird/lib/*; do LD_LIBRARY_PATH=/usr/lib/tetron-ladybird/lib ldd "$f" | grep "not found" | sed "s|^|$f: |"; done)
    [ -z "$missing" ] && echo "ok   all libraries found" || { echo "FAIL $missing"; exit 1; }
    mkdir -p /tmp/p && echo "<p>Release check page: tetron works.</p>" > /tmp/p/index.html
    # A 120x40 terminal; the browser runs 20 s, then is stopped.
    TERM=xterm-256color COLUMNS=120 LINES=40 timeout 20 script -qfec "stty cols 120 rows 40; tetron-ladybird file:///tmp/p/index.html" /tmp/out >/dev/null 2>&1 || true
    # Characters are placed with cursor moves (spaces too): drop escape sequences and spaces first.
    log=/root/.local/state/tetron-ladybird/log
    if grep -i -E "crash|could not load" $log; then echo "FAIL helper errors in the log"; exit 1; fi
    if sed -e "s/\x1b\[[0-9;?<>:]*[a-zA-Z]//g" /tmp/out | tr -d " \r\n" | grep -q "Releasecheckpage:tetronworks"; then echo "ok   page text rendered"
    else echo "FAIL page text not in output"; tail -20 $log; exit 1; fi'
