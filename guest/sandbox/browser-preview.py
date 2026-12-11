"""Serve this VM's working copy to its dedicated Firefox profile over loopback."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import mimetypes
import os
import shutil
import stat
from urllib.parse import unquote, urlsplit

ROOT = os.open("/workspace", os.O_DIRECTORY | os.O_RDONLY)
class Preview(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        path = unquote(urlsplit(self.path).path)
        parts = path.strip("/").split("/") if path.strip("/") else ["index.html"]
        if any(part in ("", ".", "..") or "\0" in part for part in parts):
            self.send_error(400)
            return
        fd = os.dup(ROOT)
        try:
            for part in parts[:-1]:
                nxt = os.open(part, os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
                os.close(fd)
                fd = nxt
            item = os.open(parts[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
            with os.fdopen(item, "rb") as src:
                info = os.fstat(src.fileno())
                if not stat.S_ISREG(info.st_mode) or info.st_size > 16 << 20:
                    self.send_error(403)
                    return
                self.send_response(200)
                self.send_header("Content-Type", mimetypes.guess_type(parts[-1])[0] or "application/octet-stream")
                self.send_header("Content-Length",str(info.st_size))
                self.send_header("Cache-Control","no-store")
                self.end_headers()
                shutil.copyfileobj(src,self.wfile)
        except FileNotFoundError:
            self.send_error(404, "Create index.html in /workspace to preview this project.")
        except (PermissionError,NotADirectoryError,OSError,ValueError):
            self.send_error(403)
        finally:
            os.close(fd)

ThreadingHTTPServer(("127.0.0.1",8173),Preview).serve_forever()
