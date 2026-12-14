#!/usr/bin/env python3
"""Screenshot of tetron-ladybird with Kitty graphics, without a terminal.

Runs tetron-ladybird on URL in a pty whose size includes pixels (so the UI
paints at the terminal's resolution), forces Kitty graphics, records the
output, and plays it back on a small emulator: cells (cursor moves, SGR
colors, text, quadrant blocks) plus Kitty images (a=T transmit and place,
a=p place, a=d delete). Saves the screen as a PNG, and prints what the
graphics stream did (bytes, images, commands).

Usage: scripts/kitty-shot.py URL OUT.png [COLS ROWS WAIT_SECONDS CELL_W CELL_H] [--at SEC:INPUT ...]
INPUT is sent to the terminal at SEC seconds; Python escapes work, and
click:COL,ROW (1-based cells) sends a left click there.
Run with: uv run -q --with pillow python3 scripts/kitty-shot.py ...
"""

import base64
import fcntl
import importlib.util
import io
import os
import pty
import re
import select
import signal
import struct
import sys
import termios
import time
import zlib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("ansi_to_png", ROOT / "scripts" / "ansi-to-png.py")
a2p = importlib.util.module_from_spec(spec)
spec.loader.exec_module(a2p)


def input_bytes(text):
    if text.startswith("click:"):
        col, row = text[6:].split(",")
        return f"\x1b[<0;{col};{row}M\x1b[<0;{col};{row}m".encode()
    return text.encode().decode("unicode_escape").encode()


def record(url, cols, rows, cw, ch, wait, inputs=()):
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, cols * cw, rows * ch))
        env = dict(os.environ, TETRON_LADYBIRD_IMAGES="kitty", COLORTERM="truecolor", TERM="xterm-256color")
        # TETRON_LADYBIRD_BIN: another build or layout (the macOS bundle).
        binary = os.environ.get("TETRON_LADYBIRD_BIN") or str(ROOT / "build" / "ladybird-prefix" / "bin" / "tetron-ladybird")
        os.execve(binary, [binary, url], env)
    out = bytearray()
    start = time.time()
    end = start + wait
    todo = sorted(inputs)
    while time.time() < end:
        while todo and time.time() - start >= todo[0][0]:
            os.write(fd, todo.pop(0)[1])
        r, _, _ = select.select([fd], [], [], 0.2)
        if r:
            try:
                out += os.read(fd, 1 << 16)
            except OSError:
                break
    os.kill(pid, signal.SIGTERM)
    time.sleep(0.5)
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    return bytes(out)


class Emu:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        self.grid = [[(" ", a2p.DEF_FG, a2p.DEF_BG) for _ in range(cols)] for _ in range(rows)]
        self.x = self.y = 0
        self.fg, self.bg = a2p.DEF_FG, a2p.DEF_BG
        self.images = {}      # id -> PIL image
        self.placed = {}      # id -> (col, row, cols, rows)
        self.pending = None   # (control, payload parts) of a chunked a=T
        self.stats = {"T": 0, "p": 0, "d": 0, "bytes": 0}

    def sgr(self, params):
        p = [int(x) if x else 0 for x in re.split("[;:]", params)] if params else [0]
        i = 0
        while i < len(p):
            c = p[i]
            if c == 0:
                self.fg, self.bg = a2p.DEF_FG, a2p.DEF_BG
            elif c in (38, 48) and i + 1 < len(p):
                col = None
                if p[i + 1] == 2 and i + 4 < len(p):
                    col = tuple(p[i + 2:i + 5]); i += 4
                elif p[i + 1] == 5 and i + 2 < len(p):
                    col = a2p.xterm256(p[i + 2]); i += 2
                if col:
                    if c == 38:
                        self.fg = col
                    else:
                        self.bg = col
            i += 1

    def gfx(self, body):
        control, _, payload = body.partition(b";")
        keys = dict(kv.split("=", 1) for kv in control.decode().split(",") if "=" in kv)
        self.stats["bytes"] += len(body)
        if self.pending is not None:
            self.pending[1].append(payload)
            if keys.get("m", "0") == "0":
                k, parts = self.pending
                self.pending = None
                self.transmit(k, b"".join(parts))
            return
        a = keys.get("a", "t")
        if a in ("T", "t"):
            if keys.get("m", "0") == "1":
                self.pending = (keys, [payload])
            else:
                self.transmit(keys, payload)
        elif a == "p":
            self.stats["p"] += 1
            self.placed[int(keys["i"])] = (self.x, self.y, int(keys["c"]), int(keys["r"]))
        elif a == "d":
            self.stats["d"] += 1
            i = int(keys.get("i", 0))
            self.placed.pop(i, None)
            self.images.pop(i, None)

    def transmit(self, keys, payload):
        self.stats["T"] += 1
        data = base64.b64decode(payload)
        if keys.get("o") == "z":
            data = zlib.decompress(data)
        i = int(keys.get("i", 0))
        if keys.get("f") == "100":
            self.images[i] = Image.open(io.BytesIO(data)).convert("RGB")
        else:
            w, h = int(keys["s"]), int(keys["v"])
            self.images[i] = Image.frombytes("RGB" if keys.get("f") == "24" else "RGBA", (w, h), data)
        if keys.get("a") == "T":
            self.placed[i] = (self.x, self.y, int(keys["c"]), int(keys["r"]))

    def feed(self, data):
        i, n = 0, len(data)
        while i < n:
            b = data[i]
            if b == 0x1B and i + 1 < n:
                k = data[i + 1]
                if k == ord("["):
                    m = re.compile(rb"\x1b\[([0-9;:?<>=]*)([ -/]*)([@-~])").match(data, i)
                    if not m:
                        i += 1
                        continue
                    params, final = m.group(1).decode(), m.group(3)
                    if final == b"H":
                        p = [int(x) if x else 1 for x in params.split(";")] if params else [1, 1]
                        self.y, self.x = p[0] - 1, (p[1] if len(p) > 1 else 1) - 1
                    elif final == b"m":
                        self.sgr(params)
                    elif final == b"J" and params == "2":
                        self.grid = [[(" ", a2p.DEF_FG, a2p.DEF_BG) for _ in range(self.cols)] for _ in range(self.rows)]
                        self.placed.clear()
                    i = m.end()
                    continue
                if k in (ord("_"), ord("P"), ord("]")):
                    end = data.find(b"\x1b\\", i)
                    bel = data.find(b"\x07", i) if k == ord("]") else -1
                    if bel != -1 and (end == -1 or bel < end):
                        i = bel + 1
                        continue
                    if end == -1:
                        break
                    if k == ord("_") and data[i + 2:i + 3] == b"G":
                        self.gfx(data[i + 3:end])
                    i = end + 2
                    continue
                i += 2
                continue
            if b < 0x20:
                i += 1
                continue
            # One UTF-8 character.
            length = 1 if b < 0x80 else 2 if b < 0xE0 else 3 if b < 0xF0 else 4
            c = data[i:i + length].decode("utf-8", "replace")
            if 0 <= self.y < self.rows and 0 <= self.x < self.cols:
                self.grid[self.y][self.x] = (c, self.fg, self.bg)
            self.x += 1
            i += length

    def render(self, cw, ch, out):
        img = Image.new("RGB", (self.cols * cw, self.rows * ch), a2p.DEF_BG)
        d = ImageDraw.Draw(img)
        font = ImageFont.truetype(a2p.FONT, int(ch * 0.8))
        for y, row in enumerate(self.grid):
            for x, (c, fg, bg) in enumerate(row):
                x0, y0 = x * cw, y * ch
                d.rectangle([x0, y0, x0 + cw - 1, y0 + ch - 1], fill=bg)
                if c in a2p.BLOCKS:
                    for a, b, e, f in a2p.BLOCKS[c]:
                        d.rectangle([x0 + a * cw // 8, y0 + b * ch // 8, x0 + e * cw // 8 - 1, y0 + f * ch // 8 - 1], fill=fg)
                elif c.strip():
                    d.text((x0, y0 + ch * 0.05), c, font=font, fill=fg)
        for i, (col, row, c, r) in self.placed.items():
            if i in self.images:
                im = self.images[i].resize((c * cw, r * ch), Image.LANCZOS)
                img.paste(im, (col * cw, row * ch), im if im.mode == "RGBA" else None)
        img.save(out, optimize=True)


def main():
    args, inputs = [], []
    argv = sys.argv[1:]
    while argv:
        a = argv.pop(0)
        if a == "--at":
            sec, _, text = argv.pop(0).partition(":")
            inputs.append((float(sec), input_bytes(text)))
        else:
            args.append(a)
    url, out = args[0], args[1]
    cols, rows, wait, cw, ch = (list(map(int, args[2:7])) + [0] * 5)[:5]
    cols, rows, wait, cw, ch = cols or 120, rows or 40, wait or 15, cw or 7, ch or 14
    data = record(url, cols, rows, cw, ch, wait, inputs)
    Path(out).with_suffix(".raw").write_bytes(data)
    emu = Emu(cols, rows)
    emu.feed(data)
    emu.render(cw, ch, out)
    s = emu.stats
    print(f"output {len(data)} bytes, graphics {s['bytes']} bytes: {s['T']} transmits, {s['p']} places, {s['d']} deletes; {len(emu.placed)} images on screen")


if __name__ == "__main__":
    main()
