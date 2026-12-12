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


# No model-provided URL or destination. A fresh file lives outside /workspace
# so that review and patch export do not include a fetched archive by default.
_RESOURCE = """
import hashlib, json, os, subprocess, sys, tempfile
url, expected = sys.argv[1:]
result = subprocess.run(['/usr/local/bin/deskvm-get', url], capture_output=True)
if result.returncode:
    sys.exit('Resource unavailable. Check the request in DeskVM.')
body = result.stdout
if not 0 < len(body) <= 4194304 or hashlib.sha256(body).hexdigest() != expected:
    sys.exit('Unexpected resource size or SHA-256. Nothing staged.')
fd, name = tempfile.mkstemp(dir='/tmp', prefix='deskvm-resource-')
try:
    with os.fdopen(fd, 'wb') as out:
        out.write(body)
except OSError:
    os.unlink(name)
    sys.exit('Could not stage resource.')
print(json.dumps(dict(path=name, bytes=len(body), sha256=expected)))
"""


def resource_command(grant, request_id, sha256):
    """Build a guest command exclusively from the approved grant and reviewed digest."""
    import re
    if (not grant or grant["request"] != request_id or grant["state"] not in ("approved", "in_use", "completed")
            or not re.fullmatch(r"[a-z0-9.-]+/deskvm/v1/[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}", grant["host"])):
        raise ValueError("A matching approved resource is required.")
    if not re.fullmatch(r"[0-9a-f]{64}", sha256):
        raise ValueError("Supply the reviewed SHA-256.")
    return ["/usr/bin/python3", "-I", "-c", _RESOURCE, "https://" + grant["host"], sha256]
