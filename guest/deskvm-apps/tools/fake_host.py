#!/usr/bin/env python3
"""Fake deskvm host for testing deskvm-apps over TCP (wire protocol v1, docs/SEAMLESS-APPS.md).

Listens on TCP, starts deskvm-apps with --tcp (or waits for one), plays the host: HostHello,
Launch, Configure, Focus, Key, PointerMove, Scroll, CloseRequest. Rebuilds each window's image
from Frames and writes PNGs. Exits non-zero if a check fails.

  python3 tools/fake_host.py --compositor ~/target-apps/release/deskvm-apps --app foot --out tools/out
  python3 tools/fake_host.py --compositor ~/target-apps/release/deskvm-apps --app firefox --out tools/out
"""

import argparse
import http.server
import os
import queue
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

import numpy as np
from PIL import Image

# ---- protocol ----

HOST_HELLO, CONFIGURE, CLOSE_REQUEST, FOCUS, KEY, POINTER_MOVE, BUTTON, SCROLL, LAUNCH, POINTER_LEAVE = range(100, 110)
HELLO, WINDOW_NEW, WINDOW_TITLE, FRAME, WINDOW_CLOSE, SIZE_HINTS, CURSOR = range(1, 8)
NAMES = {1: "Hello", 2: "WindowNew", 3: "WindowTitle", 4: "Frame", 5: "WindowClose", 6: "SizeHints", 7: "Cursor"}


def msg(ty, payload=b""):
    return struct.pack("<IHH", len(payload) + 4, ty, 0) + payload


def pstr(s):
    b = s.encode()
    return struct.pack("<I", len(b)) + b


def gstr(b, off):
    (n,) = struct.unpack_from("<I", b, off)
    return b[off + 4 : off + 4 + n].decode("utf-8", "replace"), off + 4 + n


# evdev codes
KEYS = {}
for i, c in enumerate("1234567890-="):
    KEYS[c] = (2 + i, False)
for i, c in enumerate("qwertyuiop[]"):
    KEYS[c] = (16 + i, False)
for i, c in enumerate("asdfghjkl;'"):
    KEYS[c] = (30 + i, False)
for i, c in enumerate("zxcvbnm,./"):
    KEYS[c] = (44 + i, False)
for c, base in zip("!@#$%^&*()_+", "1234567890-="):
    KEYS[c] = (KEYS[base][0], True)
for c in "abcdefghijklmnopqrstuvwxyz":
    KEYS[c.upper()] = (KEYS[c][0], True)
KEYS[":"] = (KEYS[";"][0], True)
KEYS[" "] = (57, False)
KEY_ENTER, KEY_LEFTSHIFT, KEY_LEFTCTRL, KEY_L, KEY_ESC = 28, 42, 29, 38, 1
BTN_LEFT, BTN_RIGHT = 0x110, 0x111


class Host:
    def __init__(self, conn):
        self.conn = conn
        self.lock = threading.Lock()
        self.events = queue.Queue()
        self.windows = {}  # id -> dict(w, h, title, app_id, img (H,W,4) uint8)
        self.frames = []  # (time, id, bytes, buf_w, buf_h, nrects, full)
        self.log = []
        self.closed = set()
        self.cursor = None
        self.errors = []
        threading.Thread(target=self.reader, daemon=True).start()

    def send(self, ty, payload=b""):
        self.conn.sendall(msg(ty, payload))

    def recv_exact(self, n):
        buf = bytearray()
        while len(buf) < n:
            chunk = self.conn.recv(min(n - len(buf), 1 << 20))
            if not chunk:
                raise EOFError
            buf += chunk
        return bytes(buf)

    def reader(self):
        try:
            while True:
                (ln,) = struct.unpack("<I", self.recv_exact(4))
                body = self.recv_exact(ln)
                ty, _ = struct.unpack_from("<HH", body, 0)
                self.handle(ty, body[4:], ln + 4)
        except (EOFError, OSError) as e:
            self.events.put(("eof", str(e)))

    def handle(self, ty, p, total):
        now = time.time()
        with self.lock:
            if ty == HELLO:
                (ver,) = struct.unpack_from("<I", p)
                self.events.put(("hello", ver))
            elif ty == WINDOW_NEW:
                wid, w, h = struct.unpack_from("<Iii", p)
                title, off = gstr(p, 12)
                app_id, off = gstr(p, off)
                self.windows[wid] = dict(w=w, h=h, title=title, app_id=app_id, img=None)
                self.log.append((now, "WindowNew", wid, w, h, title, app_id))
                self.events.put(("new", wid))
            elif ty == WINDOW_TITLE:
                (wid,) = struct.unpack_from("<I", p)
                title, _ = gstr(p, 4)
                if wid in self.windows:
                    self.windows[wid]["title"] = title
                self.log.append((now, "WindowTitle", wid, title))
                self.events.put(("title", wid, title))
            elif ty == FRAME:
                wid, bw, bh, n = struct.unpack_from("<IIII", p)
                win = self.windows.get(wid)
                if win is None:
                    self.errors.append(f"Frame for unknown window {wid}")
                    return
                img = win["img"]
                full = False
                if img is None or img.shape[0] != bh or img.shape[1] != bw:
                    img = np.zeros((bh, bw, 4), np.uint8)
                    win["img"] = img
                    full = True  # must be covered by the first rect
                off = 16
                rects = []
                for _ in range(n):
                    x, y, w, h = struct.unpack_from("<IIII", p, off)
                    off += 16
                    sz = w * h * 4
                    if x + w > bw or y + h > bh:
                        self.errors.append(f"rect {x},{y} {w}x{h} outside {bw}x{bh}")
                        return
                    img[y : y + h, x : x + w] = np.frombuffer(p, np.uint8, sz, off).reshape(h, w, 4)
                    off += sz
                    rects.append((x, y, w, h))
                if off != len(p):
                    self.errors.append(f"Frame size mismatch: parsed {off}, payload {len(p)}")
                if full and (n < 1 or rects[0] != (0, 0, bw, bh)):
                    self.errors.append(f"first Frame at {bw}x{bh} does not cover the buffer: {rects[:2]}")
                covers = any(r == (0, 0, bw, bh) for r in rects)
                self.frames.append((now, wid, total, bw, bh, n, covers))
                self.events.put(("frame", wid))
            elif ty == WINDOW_CLOSE:
                (wid,) = struct.unpack_from("<I", p)
                self.closed.add(wid)
                self.log.append((now, "WindowClose", wid))
                self.events.put(("close", wid))
            elif ty == SIZE_HINTS:
                vals = struct.unpack_from("<Iiiii", p)
                self.log.append((now, "SizeHints") + vals)
            elif ty == CURSOR:
                (self.cursor,) = struct.unpack_from("<I", p)
            else:
                self.errors.append(f"unknown message type {ty}")

    # ---- helpers ----

    def wait(self, pred, timeout, what):
        end = time.time() + timeout
        while time.time() < end:
            with self.lock:
                if pred():
                    return True
            time.sleep(0.02)
        raise TimeoutError(what)

    def quiet(self, wid, gap=1.0, timeout=20):
        """Wait until no Frame for `wid` arrived for `gap` seconds."""
        end = time.time() + timeout
        while time.time() < end:
            with self.lock:
                last = max([f[0] for f in self.frames if f[1] == wid], default=0)
            if time.time() - last >= gap:
                return
            time.sleep(0.05)

    def snapshot(self, wid):
        with self.lock:
            img = self.windows[wid]["img"]
            return None if img is None else img.copy()

    def bytes_between(self, wid, t0, t1):
        with self.lock:
            fs = [f for f in self.frames if f[1] == wid and t0 <= f[0] < t1]
        return len(fs), sum(f[2] for f in fs)

    def key(self, wid, code, pressed):
        self.send(KEY, struct.pack("<III", wid, code, 1 if pressed else 0))

    def tap(self, wid, code, shift=False, ctrl=False):
        if ctrl:
            self.key(wid, KEY_LEFTCTRL, True)
        if shift:
            self.key(wid, KEY_LEFTSHIFT, True)
        self.key(wid, code, True)
        self.key(wid, code, False)
        if shift:
            self.key(wid, KEY_LEFTSHIFT, False)
        if ctrl:
            self.key(wid, KEY_LEFTCTRL, False)

    def type(self, wid, text, delay=0.03):
        for c in text:
            code, shift = KEYS[c]
            self.tap(wid, code, shift)
            time.sleep(delay)


def cpu_seconds(pid):
    with open(f"/proc/{pid}/stat") as f:
        parts = f.read().rsplit(")", 1)[1].split()
    return (int(parts[11]) + int(parts[12])) / os.sysconf("SC_CLK_TCK")


def save_png(img, path):
    # BGRA premultiplied -> RGBA for viewing (alpha forced opaque on a white background).
    rgb = img[:, :, [2, 1, 0]].astype(np.uint16)
    a = img[:, :, 3:4].astype(np.uint16)
    rgb = rgb + (255 - a)  # premultiplied over white
    Image.fromarray(np.clip(rgb, 0, 255).astype(np.uint8)).save(path)


def changed_bbox(a, b):
    if a is None or b is None or a.shape != b.shape:
        return "size"
    d = np.any(a != b, axis=2)
    if not d.any():
        return None
    ys, xs = np.nonzero(d)
    return (int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1, int(d.sum()))


class Checks:
    def __init__(self):
        self.results = []

    def check(self, name, ok, detail=""):
        self.results.append((name, ok, detail))
        print(f"[{'PASS' if ok else 'FAIL'}] {name} {detail}", flush=True)
        return ok


TEST_PAGE = """<!doctype html><html><head><title>DESKVM TEST PAGE</title>
<style>body{font:24px sans-serif;margin:40px} p:nth-child(odd){background:#cde}</style></head>
<body><h1>deskvm seamless apps</h1>%s</body></html>""" % "".join(
    f"<p>Line {i}: the quick brown fox jumps over the lazy dog.</p>" for i in range(300)
)


def serve_page(port):
    d = tempfile.mkdtemp(prefix="deskvm-page-")
    with open(os.path.join(d, "index.html"), "w") as f:
        f.write(TEST_PAGE)

    class H(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *a, **k):
            super().__init__(*a, directory=d, **k)

        def log_message(self, *a):
            pass

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", port), H)
    srv.page_dir = d
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=7199)
    ap.add_argument("--compositor", help="path to deskvm-apps; started with --tcp")
    ap.add_argument("--socket-name", default="deskvm-apps-test")
    ap.add_argument("--app", choices=["foot", "firefox"], default="foot")
    ap.add_argument("--out", default="tools/out")
    ap.add_argument("--wayland-debug", action="store_true", help="run the app with WAYLAND_DEBUG=1")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    ck = Checks()

    lsock = socket.socket()
    lsock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    lsock.bind(("127.0.0.1", args.port))
    lsock.listen(1)
    comp = None
    if args.compositor:
        comp = subprocess.Popen(
            [args.compositor, "--tcp", f"127.0.0.1:{args.port}", "--socket-name", args.socket_name, "--verbose"],
            stderr=open(os.path.join(args.out, f"compositor-{args.app}.log"), "w"),
        )
    conn, _ = lsock.accept()
    conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    h = Host(conn)
    ev = h.events.get(timeout=5)
    ck.check("Hello v1", ev == ("hello", 1), str(ev))
    h.send(HOST_HELLO, struct.pack("<II", 1, 2))

    profile = None
    page = None
    if args.app == "foot":
        cmd = "exec foot -o font=monospace:size=11"
        pat = "foot -o font"
    else:
        profile = tempfile.mkdtemp(prefix="deskvm-ffprof-")
        with open(os.path.join(profile, "user.js"), "w") as f:
            for k, v in [
                ("browser.aboutwelcome.enabled", "false"),
                ("browser.startup.homepage_override.mstone", '"ignore"'),
                ("browser.shell.checkDefaultBrowser", "false"),
                ("datareporting.policy.dataSubmissionEnabled", "false"),
                ("toolkit.telemetry.reportingpolicy.firstRun", "false"),
                ("browser.tabs.inTitlebar", "0"),
                ("general.smoothScroll", "false"),
                ("browser.newtabpage.enabled", "false"),
            ]:
                f.write(f'user_pref("{k}", {v});\n')
        page = serve_page(8765)
        cmd = f"exec firefox --new-instance --profile {profile} about:blank"
        pat = profile

    if args.wayland_debug:
        cmd = cmd.replace("exec ", "WAYLAND_DEBUG=1 exec ", 1)
    t_launch = time.time()
    h.send(LAUNCH, pstr(cmd))
    h.wait(lambda: len(h.windows) > 0, 60, "WindowNew")
    wid = next(iter(h.windows))
    t_new = time.time()
    h.wait(lambda: any(f[1] == wid for f in h.frames), 30, "first Frame")
    t_first = time.time()
    first = [f for f in h.frames if f[1] == wid][0]
    win = h.windows[wid]
    ck.check(
        "WindowNew + first full Frame",
        first[6] and first[3] == win["w"] * 2 and first[4] == win["h"] * 2,
        f"window {wid} {win['w']}x{win['h']} pt, frame {first[3]}x{first[4]} px, {first[2]} bytes; "
        f"WindowNew after {t_new - t_launch:.2f}s, first Frame after {t_first - t_launch:.2f}s; "
        f"title={win['title']!r} app_id={win['app_id']!r}",
    )
    h.send(FOCUS, struct.pack("<II", wid, 1))
    h.quiet(wid, 1.5, 30)
    save_png(h.snapshot(wid), os.path.join(args.out, f"{args.app}-1-first.png"))

    # Idle traffic.
    t0 = time.time()
    c0 = cpu_seconds(comp.pid) if comp else 0
    time.sleep(5)
    c1 = cpu_seconds(comp.pid) if comp else 0
    n, b = h.bytes_between(wid, t0, time.time())
    ck.check("idle traffic", True, f"{n} frames, {b} bytes in 5 s; compositor CPU {100 * (c1 - c0) / 5:.1f}%")

    # Resize.
    W, H = (900, 600) if args.app == "foot" else (1000, 700)
    t0 = time.time()
    h.send(CONFIGURE, struct.pack("<Iii", wid, W, H))
    try:
        h.wait(lambda: any(f[1] == wid and f[0] >= t0 and f[3] == W * 2 and f[4] == H * 2 for f in h.frames), 15, "resized Frame")
        fr = [f for f in h.frames if f[1] == wid and f[0] >= t0 and f[3] == W * 2][0]
        ck.check("Configure resizes", fr[6], f"{W}x{H} pt -> Frame {fr[3]}x{fr[4]} px full={fr[6]} after {fr[0] - t0:.2f}s")
    except TimeoutError:
        sizes = sorted({(f[3], f[4]) for f in h.frames if f[1] == wid and f[0] >= t0})
        ck.check("Configure resizes", False, f"no {W * 2}x{H * 2} Frame; sizes after Configure: {sizes}")
    h.quiet(wid, 1.5, 20)
    before = h.snapshot(wid)
    save_png(before, os.path.join(args.out, f"{args.app}-2-resized.png"))

    # Typing.
    t0 = time.time()
    if args.app == "foot":
        h.type(wid, "echo deskvm typed this; seq 1 300")
        h.tap(wid, KEY_ENTER)
    else:
        h.tap(wid, KEY_L, ctrl=True)
        time.sleep(0.3)
        h.type(wid, "localhost:8765/")
        h.tap(wid, KEY_ENTER)
    t1 = time.time()
    n, b = h.bytes_between(wid, t0, t1)
    ck.check("typing traffic", True, f"{n} frames, {b} bytes while typing ({t1 - t0:.1f}s), {b // max(n, 1)} bytes/frame")
    if args.app == "firefox":
        try:
            h.wait(lambda: "DESKVM TEST PAGE" in h.windows[wid]["title"], 20, "title")
            ck.check("page loaded (WindowTitle)", True, repr(h.windows[wid]["title"]))
        except TimeoutError:
            ck.check("page loaded (WindowTitle)", False, repr(h.windows[wid]["title"]))
    h.quiet(wid, 1.5, 20)
    after = h.snapshot(wid)
    save_png(after, os.path.join(args.out, f"{args.app}-3-typed.png"))
    bb = changed_bbox(before, after)
    ck.check("typing changes the image", bb is not None, f"changed bbox/pixels {bb}")

    # Scroll.
    h.send(POINTER_MOVE, struct.pack("<Idd", wid, W / 2, H / 2))
    time.sleep(0.2)
    before = h.snapshot(wid)
    t0 = time.time()
    # foot sits at the bottom of its scrollback: scroll back (up); Firefox is at the top: scroll down.
    dy = -40.0 if args.app == "foot" else 40.0
    for _ in range(10):
        h.send(SCROLL, struct.pack("<Idd", wid, 0.0, dy))
        time.sleep(0.05)
    t1 = time.time()
    h.quiet(wid, 1.0, 20)
    n, b = h.bytes_between(wid, t0, time.time())
    after = h.snapshot(wid)
    save_png(after, os.path.join(args.out, f"{args.app}-4-scrolled.png"))
    bb = changed_bbox(before, after)
    ck.check("scroll changes the image", bb is not None, f"changed {bb}; {n} frames, {b} bytes, {b // max(n, 1)} bytes/frame")
    sizes = [f[2] for f in h.frames if f[1] == wid and f[0] >= t0]
    if sizes:
        print(f"      scroll frame bytes: min {min(sizes)} max {max(sizes)}")

    # Popup: right-click opens the context menu (an xdg_popup drawn into the window), Escape closes it.
    if args.app == "firefox":
        before = h.snapshot(wid)
        h.send(POINTER_MOVE, struct.pack("<Idd", wid, W / 2, H / 2))
        h.send(BUTTON, struct.pack("<III", wid, BTN_RIGHT, 1))
        time.sleep(0.05)
        h.send(BUTTON, struct.pack("<III", wid, BTN_RIGHT, 0))
        time.sleep(1.0)
        h.quiet(wid, 1.0, 10)
        menu = h.snapshot(wid)
        save_png(menu, os.path.join(args.out, f"{args.app}-5-menu.png"))
        bb = changed_bbox(before, menu)
        ck.check("right-click shows a popup menu", bb is not None and bb != "size", f"changed {bb}")
        h.tap(wid, KEY_ESC)
        time.sleep(0.5)
        h.quiet(wid, 1.0, 10)
        closed = h.snapshot(wid)
        bb = changed_bbox(before, closed)
        ck.check("Escape closes the menu (image back)", bb is None, f"diff vs before menu {bb}")

    # Reconnect: drop the connection; the compositor reconnects and re-announces the window.
    global_conn = h.conn
    global_conn.shutdown(socket.SHUT_RDWR)
    global_conn.close()
    t0 = time.time()
    conn2, _ = lsock.accept()
    conn2.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    h2 = Host(conn2)
    ev = h2.events.get(timeout=10)
    h2.send(HOST_HELLO, struct.pack("<II", 1, 2))
    try:
        h2.wait(lambda: wid in h2.windows and h2.windows[wid]["img"] is not None, 10, "re-announce")
        f = h2.frames[0]
        ck.check("reconnect re-announces with a full Frame", f[6] and f[3] == W * 2,
                 f"{ev}, after {time.time() - t0:.1f}s, WindowNew {h2.windows[wid]['w']}x{h2.windows[wid]['h']}, Frame {f[3]}x{f[4]}")
    except TimeoutError:
        ck.check("reconnect re-announces with a full Frame", False, str(ev))
    h.errors += h2.errors
    h = h2
    h2.send(FOCUS, struct.pack("<II", wid, 1))

    # Close.
    t0 = time.time()
    h.send(CLOSE_REQUEST, struct.pack("<I", wid))
    try:
        h.wait(lambda: wid in h.closed, 20, "WindowClose")
        ck.check("CloseRequest -> WindowClose", True, f"after {time.time() - t0:.2f}s")
    except TimeoutError:
        ck.check("CloseRequest -> WindowClose", False, "")
    gone = False
    for _ in range(100):
        r = subprocess.run(["pgrep", "-f", pat], capture_output=True, text=True)
        if r.returncode != 0:
            gone = True
            break
        time.sleep(0.1)
    ck.check("app process exited", gone, f"pgrep -f {pat!r}: {r.stdout.split()}")

    ck.check("no protocol errors", not h.errors, "; ".join(h.errors[:5]))
    for entry in h.log:
        print("      log:", entry)

    h.conn.close()
    if comp:
        comp.terminate()
        comp.wait(5)
    if page:
        page.shutdown()
        shutil.rmtree(page.page_dir, ignore_errors=True)
    if profile:
        shutil.rmtree(profile, ignore_errors=True)
    failed = [r for r in ck.results if not r[1]]
    print(f"{len(ck.results) - len(failed)}/{len(ck.results)} checks passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
