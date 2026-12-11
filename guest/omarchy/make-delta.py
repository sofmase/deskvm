#!/usr/bin/env python3
"""Write DeskVM's page delta from the verified factory and its seeded copy."""
import gzip
import hashlib
import struct
import sys
from pathlib import Path

FACTORY_BYTES = 20 << 30
FACTORY_SHA = "cccd3e825efc13a99daa34c0e9be44e3f0c7cd3ef124ae30bd049fb290c532f2"
PAGE_SIZE = 4096


def make_delta(factory: Path, seeded: Path, output: Path) -> None:
    if factory.stat().st_size != FACTORY_BYTES or seeded.stat().st_size != FACTORY_BYTES:
        sys.exit("Expected two 20 GiB disk images.")
    digest = hashlib.sha256()
    offset = 0
    temporary = output.with_suffix(".partial")
    with factory.open("rb") as original, seeded.open("rb") as edited, temporary.open("xb") as out:
        with gzip.GzipFile(filename="", fileobj=out, mode="wb", compresslevel=9, mtime=0) as patch:
            patch.write(b"DVMA0001")
            while before := original.read(4 * 1024 * 1024):
                after = edited.read(len(before))
                digest.update(before)
                if before != after:
                    for start in range(0, len(before), PAGE_SIZE):
                        end = start + PAGE_SIZE
                        if before[start:end] != after[start:end]:
                            patch.write(struct.pack(">Q", offset + start))
                            patch.write(after[start:end])
                offset += len(before)
    if digest.hexdigest() != FACTORY_SHA:
        temporary.unlink()
        sys.exit("The original disk is not the pinned Omarchy factory.")
    temporary.replace(output)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit("usage: make-delta.py ORIGINAL SEEDED OUTPUT.gz")
    make_delta(*map(Path, sys.argv[1:]))
