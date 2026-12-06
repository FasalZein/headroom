#!/usr/bin/env python3
"""Pixel checks on a window screenshot (e2e helper). Rectangles are in window points; the
screenshots are Retina (2x).

    scripts/region.py blue <png> <x0> <y0> <x1> <y1>        pixels of the `fill`/`pri` blue
    scripts/region.py diff <a.png> <b.png> <x0> <y0> <x1> <y1>  pixels that differ (any channel > 8)

Prints the count."""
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


def blue(p):
    """The fill / pri blue (#1b77c8 light, #5ca3ec dark) after the capture's colour management."""
    return p[2] - p[0] > 90 and p[2] > 150

def box(args):
    # Points to pixels: E2E_SCALE from scripts/e2e-env.sh (2 on Retina, 1 on the CI runner).
    scale = int(os.environ.get("E2E_SCALE", "2"))
    return [int(v) * scale for v in args]

mode = sys.argv[1]
if mode == "blue":
    _, _, px = load(sys.argv[2])
    x0, y0, x1, y1 = box(sys.argv[3:7])
    print(sum(1 for y in range(y0, y1) for x in range(x0, x1) if blue(px(x, y))))
elif mode == "diff":
    _, _, a = load(sys.argv[2])
    _, _, b = load(sys.argv[3])
    x0, y0, x1, y1 = box(sys.argv[4:8])
    print(sum(1 for y in range(y0, y1) for x in range(x0, x1) if any(abs(p - q) > 8 for p, q in zip(a(x, y), b(x, y)))))
else:
    sys.exit(f"region.py: unknown mode {mode}")
