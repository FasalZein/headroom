#!/usr/bin/env python3
"""Counts pixels in the kit tooltip fill (light mode: ink #191d23) that appear in <after> but not
in <before> (two same-size window shots, BMP). The bubble is a solid ink rectangle; text glyphs
are in both shots and cancel out. Exit 0 when at least <min> new ink pixels appear.
Usage: tooltip-pixels.py <before.bmp> <after.bmp> <min>"""
import struct, sys

INK = (0x19, 0x1D, 0x23)

def read_bmp(path):
    b = open(path, "rb").read()
    off, = struct.unpack_from("<I", b, 10)
    w, h, _, bpp = struct.unpack_from("<iiHH", b, 18)
    if bpp not in (24, 32):
        sys.exit(f"tooltip-pixels: {path}: {bpp} bits per pixel is not supported")
    step = bpp // 8
    row = (w * step + 3) & ~3
    def ink(x, y):
        i = off + y * row + x * step
        bl, g, r = b[i], b[i + 1], b[i + 2]
        return abs(r - INK[0]) <= 6 and abs(g - INK[1]) <= 6 and abs(bl - INK[2]) <= 6
    return abs(w), abs(h), ink

bw, bh, before = read_bmp(sys.argv[1])
aw, ah, after = read_bmp(sys.argv[2])
if (bw, bh) != (aw, ah):
    sys.exit(f"tooltip-pixels: shot sizes differ: {bw}x{bh} vs {aw}x{ah}")
new = sum(1 for y in range(ah) for x in range(aw) if after(x, y) and not before(x, y))
need = int(sys.argv[3])
print(f"tooltip-pixels: {new} new ink pixels (need {need})")
sys.exit(0 if new >= need else 1)
