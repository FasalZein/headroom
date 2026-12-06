#!/usr/bin/env python3
"""Finds a popup or drawer button in a window screenshot (e2e helper; Rune exposes no Accessibility
tree to System Events at the pinned rev). Prints its centre in window points: "<x> <y>".

    scripts/find-button.py <png> <kind> [column-x] [min-y]

primary: the tallest run of the pri colour (Reset now, Try again). cancel: left of primary.
keyfield: the API-key field left of the Add account sheet's Add button.
lowest-primary: the bottom-most pri button across the whole width (Settings → General: update Install).
use / useN / ok: the first (Nth) flat fill 18-28 pt tall in the column 20 pt from the right edge
(or at column-x points), below min-y points, that is not the column's most common colour (Use, OK;
in the popup the last one is Settings). uses: prints how many there are.
toggle: the "N reset credits ▸" row: the lowest text line above the popup footer's divider.
chipN: the Nth kind chip left of primary.
Points to pixels: E2E_SCALE (scripts/e2e-env.sh; 2 on Retina, 1 on the CI runner)."""
import os, struct, sys, zlib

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

S = int(os.environ.get("E2E_SCALE", "2"))
w, h, px = load(sys.argv[1])
what = sys.argv[2]
def blue(p):
    """The pri fill (#1b77c8 light, #5ca3ec dark) after the capture's colour management."""
    return p[2] - p[0] > 90 and p[2] > 150

def primary():
    best = None
    for x in range(w // 2, w - 10 * S, max(1, S)):
        y = 0
        while y < h:
            if blue(px(x, y)):
                y0 = y
                while y < h and blue(px(x, y)):
                    y += 1
                if y - y0 >= 18 * S:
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

def runs_at(x, ymin):
    """Flat fills 18-28 pt tall in column x below ymin that are not the column's commonest colour."""
    counts = {}
    for y in range(h):
        c = px(x, y)
        counts[c] = counts.get(c, 0) + 1
    bg = max(counts, key=counts.get)
    y, runs = ymin, []
    while y < h:
        c = px(x, y)
        y0 = y
        while y < h and near(px(x, y), c, 2):
            y += 1
        if 18 * S <= y - y0 <= 28 * S and not near(c, bg, 4) and not blue(c):
            runs.append((y0 + y) // 2)
    return runs

def toggle():
    bg = px(6 * S, h // 2)
    xs = range(int(w * 0.05), int(w * 0.95))
    def line(y):  # a divider: one colour, not the surface, across the width
        c = px(w // 2, y)
        return not near(c, bg, 3) and sum(near(px(x, y), c, 3) for x in xs) >= 0.9 * len(xs)
    def text(y):
        return any(sum(abs(a - b) for a, b in zip(px(x, y), bg)) > 60 for x in range(12 * S, int(w * 0.6)))
    y = h - 8 * S  # above the window's own bottom edge
    while y > 0 and not line(y):
        y -= 1
    if y <= 0:
        sys.exit("no footer divider")
    while y > 0 and line(y):
        y -= 1
    while y > 0 and not text(y):
        y -= 1
    y1 = y
    while y > 0 and text(y):
        y -= 1
    if y <= 0:
        sys.exit("no text above the footer divider")
    print(40, (y + y1) // 2 // S)

if what.startswith("chip"):
    # chipN: the Nth kind chip in the primary button's row (a fill that differs from the panel's).
    n = int(what[4:])
    x0, x1, cy = primary()
    y = cy - 8 * S  # above the labels' glyphs, inside the 24 pt buttons
    panel = px(22 * S, y)  # the panel's left padding
    runs, x = [], 24 * S
    while x < x0:
        c = px(x, y)
        if not near(c, panel, 3) and not blue(c) and near(px(x + 1, y), c, 3):
            s = x
            while x < x0 and near(px(x, y), c, 3):
                x += 1
            if x - s >= 15 * S:
                runs.append((s + x) // 2)
        x += 1
    if len(runs) < n + 1:
        sys.exit(f"no chip {n} (runs {runs})")
    print(runs[n - 1] // S, cy // S)
elif what in ("primary", "cancel", "keyfield"):
    x0, x1, cy = primary()
    # keyfield: the 200 pt API-key field 8 pt left of the Add sheet's Add button (add_sheet.rs).
    x = (x0 + x1) // 2 if what == "primary" else x0 - (8 + 29) * S if what == "cancel" else x0 - (8 + 100) * S
    print(x // S, cy // S)
elif what == "toggle":
    toggle()
elif what == "lowest-primary":
    # The bottom-most pri-coloured button across the whole width (Settings → General's update row: Install).
    for y in range(h - 1, 0, -1):
        xs = [x for x in range(w) if blue(px(x, y))]
        if len(xs) >= 30 * S:
            run = [x for x in xs if x - xs[0] < 120 * S]
            mid = run[len(run) // 2]
            ys = [yy for yy in range(max(0, y - 30 * S), y + 1) if blue(px(mid, yy))]
            if len(ys) >= 14 * S:
                print((run[0] + run[-1]) // 2 // S, (ys[0] + ys[-1]) // 2 // S)
                sys.exit(0)
    sys.exit("no primary button")
else:
    x = int(sys.argv[3]) * S if len(sys.argv) > 3 else w - 20 * S
    ymin = int(sys.argv[4]) * S if len(sys.argv) > 4 else 0
    runs = runs_at(x, ymin)
    if what == "uses":
        print(len(runs))
        sys.exit(0)
    n = int(what[3:]) if what.startswith("use") and what[3:] else 1
    # In the popup the last fill is Settings, so a Use / OK needs one more.
    need = n + 1 if len(sys.argv) <= 3 else n
    if len(runs) < need:
        sys.exit(f"no {what} button (runs {runs})")
    print(x // S, runs[n - 1] // S)
