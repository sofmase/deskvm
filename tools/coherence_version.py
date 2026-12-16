#!/usr/bin/env python3
"""Print the Apps mode agent's source version, as build.rs computes COHERENCE_VERSION.

FNV-1a 64 over each file's path and contents under guest/deskvm-coherence, in path order,
skipping __pycache__, target, *.pyc and dot names. Run from anywhere; tools/build-debian-agent.sh
stores the result next to the binary, and build.rs refuses a binary whose version differs.
"""
import os
import sys

root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
os.chdir(root)


def walk(d):
    out = []
    for name in os.listdir(d):
        p = d + "/" + name
        if name in ("__pycache__", "target") or name.endswith(".pyc") or name.startswith("."):
            continue
        if os.path.isdir(p):
            out.extend(walk(p))
        else:
            out.append(p)
    return out


h = 0xCBF29CE484222325
for f in sorted(walk("guest/deskvm-coherence"), key=lambda p: p.split("/")):
    with open(f, "rb") as fh:
        data = fh.read()
    for b in f.encode() + data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
sys.stdout.write("%016x\n" % h)
