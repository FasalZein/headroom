#!/usr/bin/env python3
"""Placeholder app icon as a PNG, the same art as scripts/icon.swift (a ring on a rounded square),
for platforms without CoreGraphics. Standard library only.
Usage: scripts/icon-png.py <out.png> <size>"""
import math
import struct
import sys
import zlib

if len(sys.argv) != 3:
    sys.exit("usage: scripts/icon-png.py <out.png> <size>")
out, size = sys.argv[1], int(sys.argv[2])
if size < 16:
    sys.exit(f"icon-png: size {size} is below 16")

TILE = (28, 33, 43)  # 0.11, 0.13, 0.17 in icon.swift
RING = (92, 209, 158)  # 0.36, 0.82, 0.62
SAMPLES = 4  # per axis, for anti-aliased edges


def colour(x, y):
    """Colour at (x, y) in units of the icon size, or None outside the tile."""
    lo, hi, r = 0.1, 0.9, 0.18
    cx, cy = min(max(x, lo + r), hi - r), min(max(y, lo + r), hi - r)
    if not (lo <= x <= hi and lo <= y <= hi) or math.hypot(x - cx, y - cy) > r:
        return None
    ring_radius, half_width = 0.4 - 0.17, 0.035
    return RING if abs(math.hypot(x - 0.5, y - 0.5) - ring_radius) <= half_width else TILE


rows = []
for py in range(size):
    row = bytearray([0])  # filter type: none
    for px in range(size):
        acc, hits = [0, 0, 0], 0
        for sy in range(SAMPLES):
            for sx in range(SAMPLES):
                c = colour((px + (sx + 0.5) / SAMPLES) / size, (py + (sy + 0.5) / SAMPLES) / size)
                if c:
                    hits += 1
                    acc = [a + b for a, b in zip(acc, c)]
        if hits:
            row += bytes([round(a / hits) for a in acc] + [round(255 * hits / SAMPLES**2)])
        else:
            row += bytes(4)
    rows.append(bytes(row))


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


png = b"\x89PNG\r\n\x1a\n"
png += chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(b"".join(rows), 9))
png += chunk(b"IEND", b"")
with open(out, "wb") as f:
    f.write(png)
