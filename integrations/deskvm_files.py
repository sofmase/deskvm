"""Guest file transfer program shared by DeskVM harness adapters."""
# Runs solely in the VM, under the workspace user. Put staged chunks in the
# destination's directory so publishing the completed file is one atomic rename.
FILE = """
import base64, os, stat, sys
from pathlib import Path
action, name = sys.argv[1:3]
root = Path('/workspace')
path = root / name
if not path.resolve().is_relative_to(root) or path.resolve() == root or path.is_symlink():
    sys.exit('invalid_path')
if action == 'read':
    if not path.exists(): sys.exit('file_not_found')
    if not path.is_file(): sys.exit('invalid_path')
    with path.open('rb') as f: data = f.read(4 * 1024 * 1024 + 1)
    if len(data) > 4 * 1024 * 1024: sys.exit('File exceeds the 4 MiB download limit.')
    print(base64.b64encode(data).decode())
else:
    staging_id, offset, encoded, last = sys.argv[3:]
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.parent / ('.deskvm-upload-' + staging_id)
    flags = os.O_WRONLY | os.O_NOFOLLOW
    flags |= os.O_CREAT | os.O_EXCL if int(offset) == 0 else 0
    with os.fdopen(os.open(tmp, flags, 0o600),'wb') as f:
        if f.seek(0,2) != int(offset): sys.exit('Upload interrupted.')
        f.write(base64.b64decode(encoded,validate=True))
        f.flush()
        if last == 'yes':
            if path.exists(): os.fchmod(f.fileno(), stat.S_IMODE(path.stat().st_mode) & 0o777)
            os.fsync(f.fileno())
    if last == 'yes': os.replace(tmp, path)
"""

ABORT = """
import sys
from pathlib import Path
root = Path('/workspace')
path = root / sys.argv[1]
if not path.resolve().is_relative_to(root) or path.resolve() == root or path.is_symlink():
    sys.exit('invalid_path')
(path.parent / ('.deskvm-upload-' + sys.argv[2])).unlink(missing_ok=True)
"""
