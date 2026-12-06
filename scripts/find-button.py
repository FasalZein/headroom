#!/usr/bin/env python3
"""Finds a popup button in a window screenshot (e2e helper; Rune exposes no Accessibility tree to
System Events at the pinned rev). Prints its centre in window points: "<x> <y>".

    scripts/find-button.py <png> <use|cancel|primary|ok>

primary: the tallest run of the pri colour (Reset now, Try again). cancel: left of primary.
use / ok: the first btn-filled run in the column 20 pt from the right edge (inside the button's right padding) (Use credit, OK); a
run is a flat fill 18-28 pt tall that is not the surface colour; the last one is Settings. Retina (2x) shots."""
import struct, sys, zlib

def load(path):
    data = open(path, "rb").read()
    pos, chunks = 8, []
    w = h = None
    idat = b""
    while pos < len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            w, h, depth, ctype = struct.unpack(">IIBB", body[:10])
            assert depth == 8 and ctype in (2, 6), (depth, ctype)
            bpp = 4 if ctype == 6 else 3
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw = zlib.decompress(idat)
    stride = w * bpp
    rows, prev = [], bytearray(stride)
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
            if f == 1: line[i] = (line[i] + a) & 255
            elif f == 2: line[i] = (line[i] + b) & 255
            elif f == 3: line[i] = (line[i] + (a + b) // 2) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append(line)
        prev = line
    return w, h, lambda x, y: tuple(rows[y][x * bpp:x * bpp + 3])

def near(p, q, t=6):
    return all(abs(a - b) <= t for a, b in zip(p, q))

w, h, px = load(sys.argv[1])
# The constants below are for Retina (2x) shots. On a 1x display (the CI runner; E2E_SCALE from
# scripts/e2e-env.sh) read the shot as if doubled, so the printed points stay right.
_scale = int(__import__("os").environ.get("E2E_SCALE", "2"))
if _scale == 1:
    _px1 = px
    w, h, px = w * 2, h * 2, (lambda x, y: _px1(x // 2, y // 2))
what = sys.argv[2]
def blue(p):
    """The pri fill (#1b77c8 light, #5ca3ec dark) after the capture's colour management."""
    return p[2] - p[0] > 90 and p[2] > 150

def primary():
    best = None
    for x in range(w // 2, w - 20, 2):
        y = 0
        while y < h:
            if blue(px(x, y)):
                y0 = y
                while y < h and blue(px(x, y)):
                    y += 1
                if y - y0 >= 36:
                    cy = (y0 + y) // 2
                    if best is None or x < best[0]:
                        best = (x, cy)
            y += 1
    if best is None:
        sys.exit("no primary button")
    x0, cy = best
    x1 = x0
    while x1 < w and blue(px(x1, cy)):
        x1 += 1
    return x0, x1, cy

if what.startswith("chip"):
    # chipN: the Nth kind chip in the primary button's row (a fill that differs from the panel's).
    n = int(what[4:])
    x0, x1, cy = primary()
    y = cy - 16  # above the labels' glyphs, inside the 24 pt buttons
    panel = px(44, y)  # the panel's left padding (16 pt inset + 6 pt, 2x)
    runs, x = [], 48
    while x < x0:
        c = px(x, y)
        if not near(c, panel, 3) and not blue(c) and near(px(x + 1, y), c, 3):
            s = x
            while x < x0 and near(px(x, y), c, 3):
                x += 1
            if x - s >= 30:
                runs.append((s + x) // 2)
        x += 1
    if len(runs) < n + 1:
        sys.exit(f"no chip {n} (runs {runs})")
    print(runs[n - 1] // 2, cy // 2)
elif what in ("primary", "cancel"):
    x0, x1, cy = primary()
    x = (x0 + x1) // 2 if what == "primary" else x0 - 16 - 58
    print(x // 2, cy // 2)
else:
    # Buttons are 24 pt tall flat fills that differ from the surface (sampled near the top).
    x = w - 40
    bg = px(x, 4)
    y, runs = 0, []
    while y < h:
        c = px(x, y)
        y0 = y
        while y < h and near(px(x, y), c, 2):
            y += 1
        if 36 <= y - y0 <= 56 and not near(c, bg, 4) and not blue(c):
            runs.append((y0 + y) // 2)
    if len(runs) < 2:
        sys.exit(f"no {what} button (runs {runs})")
    print(x // 2, runs[0] // 2)
