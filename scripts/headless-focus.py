#!/usr/bin/env python3
"""Lists the focusable elements and the focused one in a Rune --tree JSON (headless keyboard proof).
Usage: scripts/headless-focus.py tree.json"""
import json, sys

def walk(n, out):
    if isinstance(n, dict):
        if n.get("focusable") or n.get("focused"):
            out.append((n.get("key"), n.get("role"), bool(n.get("focused"))))
        for v in n.values():
            walk(v, out)
    elif isinstance(n, list):
        for v in n:
            walk(v, out)

out = []
walk(json.load(open(sys.argv[1])), out)
print("focused:", [k for k, _, f in out if f])
print("focusable:", len(out), [k for k, _, _ in out])
