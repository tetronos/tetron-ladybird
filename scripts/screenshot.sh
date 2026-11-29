#!/bin/sh
# Run tetron-ladybird on URL in a detached tmux session and save the terminal
# as a PNG (tmux capture-pane -e, rendered by ansi-to-png.py). For checking
# pages without a person at the terminal.
# Usage: scripts/screenshot.sh URL OUT.png [COLS ROWS WAIT_SECONDS]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
url=$1 out=$2 cols=${3:-120} rows=${4:-40} wait=${5:-12}
session=tetron-shot-$$
tmux new-session -d -s "$session" -x "$cols" -y "$rows" \
    "COLORTERM=truecolor $root/build/ladybird-prefix/bin/tetron-ladybird '$url'; sleep 600"
sleep "$wait"
tmux capture-pane -t "$session" -e -p > "${out%.png}.ansi"
tmux kill-session -t "$session"
uv run -q --with pillow python3 "$root/scripts/ansi-to-png.py" "${out%.png}.ansi" "$out"
