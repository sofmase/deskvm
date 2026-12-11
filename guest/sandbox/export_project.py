"""Capture bounded, regular workspace files for host-side patch review."""
import gzip
import io
import os
from pathlib import Path
import stat
import struct

root = Path("/workspace")
if root.is_symlink() or not root.is_dir():
    raise ValueError("The workspace directory is missing or is a link")


def walk_error(error):
    # An unreadable subtree must not masquerade as a successful deletion patch.
    raise error


size = count = 0
buffer = io.BytesIO()
with gzip.GzipFile(fileobj=buffer, mode="wb", mtime=0) as out:
    out.write(b"DVMBASE1")
    for base, dirs, files in os.walk(root, followlinks=False, onerror=walk_error):
        dirs.sort()
        dirs[:] = [d for d in dirs if d != ".git"]
        if any((Path(base) / d).is_symlink() for d in dirs):
            raise ValueError("Review supports regular files. Remove directory symlinks from the copy.")
        for filename in sorted(files):
            if filename == ".git":
                continue
            path = Path(base) / filename
            mode = path.lstat().st_mode
            if not stat.S_ISREG(mode):
                raise ValueError("Review supports regular files. Remove special files from the copy.")
            name = path.relative_to(root).as_posix().encode()
            count += 1
            if len(name)>2048 or count>4096:
                raise ValueError("Project exceeds the file count or path limit")
            with path.open("rb") as f:
                content = f.read(4 * 1024 * 1024 + 1)
            size += len(content)
            if len(content)>4*1024*1024 or size>32*1024*1024:
                raise ValueError("Project exceeds the file size limit")
            out.write(struct.pack(">I",len(name)) + name)
            out.write(struct.pack(">BI", bool(mode & 0o111), len(content)) + content)
if len(buffer.getvalue()) > 6 * 1024 * 1024:
    raise ValueError("Project exceeds the 6 MiB compressed review limit")
print(buffer.getvalue().hex())
