"""Unpack DeskVM's reviewed file list before the workspace is made available."""
import gzip
import hashlib
import os
from pathlib import Path
import struct
import sys


def exact(stream, size):
    data = stream.read(size)
    if len(data) != size:
        raise ValueError("Incomplete project file")
    return data


def unpack(archive, expected):
    with archive.open("rb") as raw:
        if hashlib.file_digest(raw, "sha256").hexdigest() != expected:
            raise ValueError("Project checksum changed")
        raw.seek(0)
        with gzip.GzipFile(fileobj=raw, mode="rb") as src:
            if exact(src, 8) != b"DVMBASE1":
                raise ValueError("Unsupported project version")
            root = Path("/workspace")
            if any(root.iterdir()):
                raise ValueError("Project destination already contains files")
            count = total = 0
            while prefix := src.read(4):
                (size,) = struct.unpack(">I", prefix)
                if not 1 <= size <= 2048:
                    raise ValueError("Invalid project path")
                name = exact(src, size).decode()
                parts = name.split("/")
                if any(p in ("", ".", "..") or p.lower() == ".git" for p in parts):
                    raise ValueError("Invalid project path")
                path = root.joinpath(*parts)
                executable, size = struct.unpack(">BI", exact(src, 5))
                count += 1
                total += size
                if executable > 1 or count > 4096 or size > 4*1024*1024 or total > 32*1024*1024:
                    raise ValueError("Project exceeds limits")
                path.parent.mkdir(parents=True, exist_ok=True)
                with path.open("xb") as output:
                    output.write(exact(src, size))
                path.chmod(0o755 if executable else 0o644)


if __name__ == "__main__":
    unpack(Path("/run/deskvm-import.gz"), sys.argv[1])
