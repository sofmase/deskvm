#!/usr/bin/env python3
"""Fake deskvm host for testing deskvm-coherence over TCP (wire protocol v2, docs/SEAMLESS-APPS.md).

Run inside the guest's KDE session (over SSH: export XDG_RUNTIME_DIR, WAYLAND_DISPLAY and
DBUS_SESSION_BUS_ADDRESS). Stops the installed user service, starts the agent with --tcp in the
session (systemd-run --user), plays the Mac: HostHello, SetMode, Launch, Focus, Key, PointerMove,
Button, Scroll, Configure, CloseRequest, Clipboard. Rebuilds every window's image from Frames
and writes PNGs. Exits non-zero if a check fails.

  python3 tools/fake_host.py --agent /usr/local/bin/deskvm-coherence --out /tmp/coh-out
"""

import argparse
import http.server
import os
import random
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

HOST_HELLO, CONFIGURE, CLOSE_REQUEST, FOCUS, KEY, POINTER_MOVE, BUTTON, SCROLL, LAUNCH, POINTER_LEAVE, SET_MODE, CLIPBOARD_TO_GUEST = range(100, 112)
HELLO, WINDOW_NEW, WINDOW_TITLE, FRAME, WINDOW_CLOSE, SIZE_HINTS, CURSOR, WINDOW_MOVE, CLIPBOARD = range(1, 10)
SCALE = 2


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
        self.hello = None
        self.windows = {}  # id -> dict(w, h, title, app_id, parent, x, y, kind, img)
        self.frames = []  # (time, id, bytes, buf_w, buf_h, nrects, covers)
        self.log = []
        self.closed = []
        self.clips = []
        self.errors = []
        self.wlock = threading.Lock()
        threading.Thread(target=self.reader, daemon=True).start()

    def send(self, ty, payload=b""):
        with self.wlock:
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
        except (EOFError, OSError):
            pass

    def handle(self, ty, p, total):
        now = time.time()
        with self.lock:
            if ty == HELLO:
                (self.hello,) = struct.unpack_from("<I", p)
            elif ty == WINDOW_NEW:
                wid, w, h = struct.unpack_from("<Iii", p)
                title, off = gstr(p, 12)
                app_id, off = gstr(p, off)
                parent, x, y, kind = struct.unpack_from("<Iiii", p, off)
                if wid in self.windows:
                    self.errors.append(f"WindowNew for open window {wid}")
                self.windows[wid] = dict(w=w, h=h, title=title, app_id=app_id, parent=parent, x=x, y=y, kind=kind, img=None, t=now)
                self.log.append((now, "WindowNew", wid, w, h, title, app_id, parent, x, y, kind))
            elif ty == WINDOW_TITLE:
                (wid,) = struct.unpack_from("<I", p)
                title, _ = gstr(p, 4)
                if wid in self.windows:
                    self.windows[wid]["title"] = title
                else:
                    self.errors.append(f"WindowTitle for unknown window {wid}")
                self.log.append((now, "WindowTitle", wid, title))
            elif ty == WINDOW_MOVE:
                wid, x, y = struct.unpack_from("<Iii", p)
                if wid in self.windows:
                    self.windows[wid]["x"], self.windows[wid]["y"] = x, y
                else:
                    self.errors.append(f"WindowMove for unknown window {wid}")
                self.log.append((now, "WindowMove", wid, x, y))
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
                    full = True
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
            elif ty == WINDOW_CLOSE:
                (wid,) = struct.unpack_from("<I", p)
                if wid not in self.windows:
                    self.errors.append(f"WindowClose for unknown window {wid}")
                else:
                    self.closed.append((now, wid, self.windows.pop(wid)))
                self.log.append((now, "WindowClose", wid))
            elif ty == SIZE_HINTS:
                vals = struct.unpack_from("<Iiiii", p)
                self.log.append((now, "SizeHints") + vals)
            elif ty == CURSOR:
                pass
            elif ty == CLIPBOARD:
                text, _ = gstr(p, 0)
                self.clips.append((now, text))
                self.log.append((now, "Clipboard", text[:60]))
            else:
                self.errors.append(f"unknown message type {ty}")

    # ---- helpers ----

    def wait(self, pred, timeout, what):
        end = time.time() + timeout
        while time.time() < end:
            with self.lock:
                r = pred()
            if r:
                return r
            time.sleep(0.02)
        raise TimeoutError(what)

    def find(self, pred):
        with self.lock:
            for wid, w in self.windows.items():
                if pred(w):
                    return wid
        return None

    def quiet(self, wid, gap=1.0, timeout=20):
        end = time.time() + timeout
        while time.time() < end:
            with self.lock:
                last = max([f[0] for f in self.frames if f[1] == wid], default=0)
            if time.time() - last >= gap:
                return
            time.sleep(0.05)

    def snapshot(self, wid):
        with self.lock:
            w = self.windows.get(wid)
            return None if w is None or w["img"] is None else w["img"].copy()

    def traffic(self, t0, t1, wid=None):
        with self.lock:
            fs = [f for f in self.frames if t0 <= f[0] < t1 and (wid is None or f[1] == wid)]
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

    def move(self, wid, x, y):
        self.send(POINTER_MOVE, struct.pack("<Idd", wid, x, y))

    def click(self, wid, x, y, button=BTN_LEFT):
        self.move(wid, x, y)
        time.sleep(0.05)
        self.send(BUTTON, struct.pack("<III", wid, button, 1))
        time.sleep(0.05)
        self.send(BUTTON, struct.pack("<III", wid, button, 0))


def cpu_seconds(pid):
    with open(f"/proc/{pid}/stat") as f:
        parts = f.read().rsplit(")", 1)[1].split()
    return (int(parts[11]) + int(parts[12])) / os.sysconf("SC_CLK_TCK")


def pids(name):
    r = subprocess.run(["pgrep", "-x", name], capture_output=True, text=True)
    return [int(p) for p in r.stdout.split()]


class Cpu:
    """CPU % of the agent and of KWin (which renders the window streams) over an interval."""

    def __init__(self, agent_pid):
        self.p = {"agent": [agent_pid], "kwin": pids("kwin_wayland")}

    def start(self):
        self.t = time.time()
        self.c = {k: sum(cpu_seconds(p) for p in v) for k, v in self.p.items()}

    def stop(self):
        dt = time.time() - self.t
        return ", ".join(f"{k} {100 * (sum(cpu_seconds(p) for p in v) - self.c[k]) / dt:.0f}%" for k, v in self.p.items())


def to_rgb(img):
    rgb = img[:, :, [2, 1, 0]].astype(np.uint16)
    a = img[:, :, 3:4].astype(np.uint16)
    return np.clip(rgb + (255 - a), 0, 255).astype(np.uint8)  # premultiplied over white


def save_png(img, path):
    if img is not None:
        Image.fromarray(to_rgb(img)).save(path)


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
<body><h1>deskvm Apps mode</h1>%s</body></html>""" % "".join(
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


def firefox_profile():
    # In $HOME, not /tmp: Ubuntu's Firefox is a snap with its own /tmp.
    profile = tempfile.mkdtemp(prefix="deskvm-ffprof-", dir=os.path.expanduser("~"))
    with open(os.path.join(profile, "user.js"), "w") as f:
        for k, v in [
            ("browser.aboutwelcome.enabled", "false"),
            ("browser.startup.homepage_override.mstone", '"ignore"'),
            ("browser.shell.checkDefaultBrowser", "false"),
            ("datareporting.policy.dataSubmissionEnabled", "false"),
            ("toolkit.telemetry.reportingpolicy.firstRun", "false"),
            ("general.smoothScroll", "false"),
            ("browser.newtabpage.enabled", "false"),
            ("trailhead.firstrun.didSeeAboutWelcome", "true"),
        ]:
            f.write(f'user_pref("{k}", {v});\n')
    return profile


QDBUS = next((q for q in ["qdbus-qt6", "qdbus6", "qdbus"] if shutil.which(q)), "qdbus")


def klipper(method, *args):
    """KDE's clipboard (Klipper, in plasmashell) over D-Bus: an independent view of the clipboard."""
    r = subprocess.run([QDBUS, "org.kde.klipper", "/klipper", f"org.kde.klipper.klipper.{method}", *args], capture_output=True, text=True, timeout=5)
    return r.stdout.rstrip("\n")


def composite(h, wid):
    """The window's image with its popups/dialogs drawn at their reported positions."""
    base = h.snapshot(wid)
    if base is None:
        return None
    out = base.copy()
    with h.lock:
        kids = [(k, dict(v)) for k, v in h.windows.items() if v["parent"] == wid and v["img"] is not None]
    for k, v in kids:
        img = v["img"]
        x, y = v["x"] * SCALE, v["y"] * SCALE
        x0, y0 = max(x, 0), max(y, 0)
        x1, y1 = min(x + img.shape[1], out.shape[1]), min(y + img.shape[0], out.shape[0])
        if x1 > x0 and y1 > y0:
            out[y0:y1, x0:x1] = img[y0 - y : y1 - y, x0 - x : x1 - x]
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=7199)
    ap.add_argument("--agent", default="/usr/local/bin/deskvm-coherence")
    ap.add_argument("--out", default="/tmp/coh-out")
    ap.add_argument("--firefox-desktop", default="", help=".desktop file for the 'launched from KDE' check")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    ck = Checks()

    subprocess.run(["systemctl", "--user", "stop", "deskvm-coherence.service"], capture_output=True)
    subprocess.run(["systemctl", "--user", "stop", "coh-test.service"], capture_output=True)
    subprocess.run(["systemctl", "--user", "reset-failed", "coh-test.service"], capture_output=True)
    lsock = socket.socket()
    lsock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    lsock.bind(("127.0.0.1", args.port))
    lsock.listen(1)
    subprocess.run(
        ["systemd-run", "--user", "--unit=coh-test", "--collect", "--quiet", args.agent, "--tcp", f"127.0.0.1:{args.port}", "--verbose"],
        check=True,
    )
    lsock.settimeout(20)
    conn, _ = lsock.accept()
    conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    agent_pid = int(subprocess.run(["systemctl", "--user", "show", "-p", "MainPID", "--value", "coh-test"], capture_output=True, text=True).stdout)
    cpu = Cpu(agent_pid)
    h = Host(conn)
    h.wait(lambda: h.hello is not None, 5, "Hello")
    ck.check("Hello v2", h.hello == 2, str(h.hello))
    h.send(HOST_HELLO, struct.pack("<II", 2, SCALE))
    time.sleep(1.0)
    ck.check("SetMode 0 by default: no windows", not h.windows, str({k: v["title"] for k, v in h.windows.items()}))
    h.send(SET_MODE, struct.pack("<I", 1))
    time.sleep(2.0)
    print("      windows at start:", {k: (v["title"], v["app_id"], v["kind"]) for k, v in h.windows.items()})
    start = set(h.windows)

    # ---- Konsole ----
    t0 = time.time()
    h.send(LAUNCH, pstr("konsole"))
    try:
        kid = h.wait(lambda: next((k for k, v in h.windows.items() if k not in start and "konsole" in v["app_id"].lower()), None), 30, "Konsole WindowNew")
        h.wait(lambda: any(f[1] == kid for f in h.frames), 15, "Konsole Frame")
        first = [f for f in h.frames if f[1] == kid][0]
        k = h.windows[kid]
        ck.check("Konsole: WindowNew + first full Frame", first[6] and first[3] == k["w"] * SCALE and first[4] == k["h"] * SCALE,
                 f"id {kid} {k['w']}x{k['h']} pt kind {k['kind']} parent {k['parent']}, Frame {first[3]}x{first[4]} px {first[2]} bytes after {first[0] - t0:.2f}s; title={k['title']!r} app_id={k['app_id']!r}")
    except TimeoutError as e:
        ck.check("Konsole: WindowNew + first full Frame", False, str(e))
        kid = None
    if kid:
        h.send(FOCUS, struct.pack("<II", kid, 1))
        time.sleep(0.5)
        h.type(kid, "echo deskvm typed this")
        h.tap(kid, KEY_ENTER)
        h.quiet(kid, 1.0)
        save_png(h.snapshot(kid), os.path.join(args.out, "konsole-1.png"))

    # ---- Firefox (test profile) ----
    page = serve_page(8765)
    profile = firefox_profile()
    t0 = time.time()
    h.send(LAUNCH, pstr(f"firefox --new-instance --profile {profile} about:blank"))
    try:
        fid = h.wait(lambda: next((k for k, v in h.windows.items() if k not in start and "firefox" in v["app_id"].lower() and v["kind"] == 0), None), 60, "Firefox WindowNew")
        h.wait(lambda: any(f[1] == fid for f in h.frames), 20, "Firefox Frame")
        first = [f for f in h.frames if f[1] == fid][0]
        f = h.windows[fid]
        ck.check("Firefox: WindowNew + first full Frame", first[6] and first[3] == f["w"] * SCALE,
                 f"id {fid} {f['w']}x{f['h']} pt, Frame {first[3]}x{first[4]} px after {first[0] - t0:.2f}s; title={f['title']!r} app_id={f['app_id']!r}")
    except TimeoutError as e:
        ck.check("Firefox: WindowNew + first full Frame", False, str(e))
        sys.exit(1)
    h.send(FOCUS, struct.pack("<II", fid, 1))
    h.quiet(fid, 1.5, 30)
    save_png(h.snapshot(fid), os.path.join(args.out, "firefox-1-first.png"))

    # Idle.
    time.sleep(1)
    t0 = time.time()
    cpu.start()
    time.sleep(5)
    n, b = h.traffic(t0, time.time())
    ck.check("idle traffic", True, f"{n} frames, {b} bytes in 5 s; CPU {cpu.stop()}")

    # Resize.
    W, H = 1000, 700
    t0 = time.time()
    h.send(CONFIGURE, struct.pack("<Iii", fid, W, H))
    try:
        h.wait(lambda: any(f[1] == fid and f[0] >= t0 and f[3] == W * SCALE and f[4] == H * SCALE for f in h.frames), 15, "resized Frame")
        fr = [f for f in h.frames if f[1] == fid and f[0] >= t0 and f[3] == W * SCALE][0]
        ck.check("Configure resizes", fr[6], f"{W}x{H} pt -> Frame {fr[3]}x{fr[4]} px full={fr[6]} after {fr[0] - t0:.2f}s")
    except TimeoutError:
        sizes = sorted({(f[3], f[4]) for f in h.frames if f[1] == fid and f[0] >= t0})
        ck.check("Configure resizes", False, f"no {W * SCALE}x{H * SCALE} Frame; sizes after Configure: {sizes}")
    h.quiet(fid, 1.5, 20)
    before = h.snapshot(fid)
    save_png(before, os.path.join(args.out, "firefox-2-resized.png"))

    # Typing a URL.
    t0 = time.time()
    cpu.start()
    h.tap(fid, KEY_L, ctrl=True)
    time.sleep(0.3)
    h.type(fid, "localhost:8765/")
    t1 = time.time()
    n, b = h.traffic(t0, t1)
    ck.check("typing traffic", True, f"{n} frames, {b} bytes while typing 16 keys ({t1 - t0:.1f}s), {b // max(n, 1)} bytes/frame; CPU {cpu.stop()}")
    h.tap(fid, KEY_ENTER)
    try:
        h.wait(lambda: "DESKVM TEST PAGE" in h.windows[fid]["title"], 20, "title")
        ck.check("page loaded (WindowTitle)", True, repr(h.windows[fid]["title"]))
    except TimeoutError:
        ck.check("page loaded (WindowTitle)", False, repr(h.windows[fid]["title"]))
    h.quiet(fid, 1.5, 20)
    after = h.snapshot(fid)
    save_png(after, os.path.join(args.out, "firefox-3-typed.png"))
    ck.check("typing changes the image", changed_bbox(before, after) is not None, f"changed {changed_bbox(before, after)}")

    # Scroll.
    h.move(fid, W / 2, H / 2)
    time.sleep(0.3)
    before = h.snapshot(fid)
    t0 = time.time()
    cpu.start()
    for _ in range(20):
        h.send(SCROLL, struct.pack("<Idd", fid, 0.0, 30.0))
        time.sleep(0.05)
    h.quiet(fid, 1.0, 20)
    n, b = h.traffic(t0, time.time())
    usage = cpu.stop()
    after = h.snapshot(fid)
    save_png(after, os.path.join(args.out, "firefox-4-scrolled.png"))
    bb = changed_bbox(before, after)
    ck.check("scroll changes the image", bb is not None, f"changed {bb}; {n} frames, {b} bytes in {time.time() - t0:.1f}s, {b // max(n, 1)} bytes/frame; CPU {usage}")

    # Right-click: the context menu is its own window (kind 2) with Firefox as parent.
    mx, my = W / 2, H / 3
    h.click(fid, mx, my, BTN_RIGHT)
    try:
        pid_ = h.wait(lambda: next((k for k, v in h.windows.items() if v["kind"] == 2 and v["img"] is not None), None), 10, "popup")
        p = h.windows[pid_]
        h.quiet(pid_, 0.8, 10)
        ok = p["parent"] == fid and abs(p["x"] - mx) < 40 and abs(p["y"] - my) < 40
        ck.check("right-click menu: kind 2, parent, position", ok,
                 f"popup {pid_} {p['w']}x{p['h']} parent {p['parent']} at {p['x']},{p['y']} (click at {mx:.0f},{my:.0f}) title={p['title']!r}")
        save_png(h.snapshot(pid_), os.path.join(args.out, "firefox-5-menu.png"))
        save_png(composite(h, fid), os.path.join(args.out, "firefox-5-menu-composite.png"))
        h.tap(fid, KEY_ESC)
        h.wait(lambda: pid_ not in h.windows, 5, "menu WindowClose")
        ck.check("Escape closes the menu (WindowClose)", True, "")
    except TimeoutError as e:
        ck.check("right-click menu: kind 2, parent, position", False, str(e))

    # Clipboard both ways.
    token = f"{random.randint(0, 1 << 30):x}"
    text = f"from the Mac ✓ {token}"
    nclips = len(h.clips)
    h.send(CLIPBOARD_TO_GUEST, pstr(text))
    time.sleep(1.0)
    got = klipper("getClipboardContents")
    ck.check("clipboard host -> guest", got == text, f"Klipper: {got!r}")
    time.sleep(0.5)
    ck.check("no echo of host clipboard", len(h.clips) == nclips, str(h.clips[nclips:]))
    text2 = f"from KDE ✓ {token}"
    klipper("setClipboardContents", text2)
    try:
        h.wait(lambda: any(c[1] == text2 for c in h.clips), 5, "Clipboard")
        ck.check("clipboard guest -> host", True, repr(text2))
    except TimeoutError:
        ck.check("clipboard guest -> host", False, str(h.clips[-3:]))
    # Copy inside Firefox (Ctrl+A in the URL bar, Ctrl+C) also reaches the host.
    h.tap(fid, KEY_L, ctrl=True)
    time.sleep(0.3)
    h.tap(fid, KEYS["c"][0], ctrl=True)
    try:
        h.wait(lambda: any("localhost:8765" in c[1] for c in h.clips), 5, "Clipboard")
        ck.check("Ctrl+C in Firefox -> host clipboard", True, repr(h.clips[-1][1]))
    except TimeoutError:
        ck.check("Ctrl+C in Firefox -> host clipboard", False, str(h.clips[-3:]))
    h.tap(fid, KEY_ESC)

    # Mode switch.
    open_ids = set(h.windows)
    t0 = time.time()
    h.send(SET_MODE, struct.pack("<I", 0))
    try:
        h.wait(lambda: not h.windows, 5, "all WindowClose")
        ck.check("SetMode 0 closes every window", True, f"{len(open_ids)} windows closed in {time.time() - t0:.2f}s")
    except TimeoutError:
        ck.check("SetMode 0 closes every window", False, str(list(h.windows)))
    time.sleep(1.0)
    ck.check("no Frames in Desktop mode", h.traffic(t0 + 0.5, time.time())[0] == 0, str(h.traffic(t0 + 0.5, time.time())))
    t0 = time.time()
    h.send(SET_MODE, struct.pack("<I", 1))
    try:
        h.wait(lambda: open_ids <= set(h.windows) and all(h.windows[i]["img"] is not None for i in open_ids), 10, "re-announce")
        fulls = all(any(f[1] == i and f[0] >= t0 and f[6] for f in h.frames) for i in open_ids)
        ck.check("SetMode 1 re-announces with full Frames", fulls, f"{len(open_ids)} windows in {time.time() - t0:.2f}s")
    except TimeoutError:
        ck.check("SetMode 1 re-announces with full Frames", False, f"have {list(h.windows)} want {open_ids}")

    # Firefox started from KDE (not through us): the user's Firefox, as from the launcher menu.
    desktop = args.firefox_desktop or next(
        (p for p in ["/usr/share/applications/org.mozilla.firefox.desktop", "/usr/share/applications/firefox.desktop", "/var/lib/snapd/desktop/applications/firefox_firefox.desktop"] if os.path.exists(p)), "")
    known = set(h.windows)
    t0 = time.time()
    for launcher in (["kioclient", "exec", desktop], ["kioclient5", "exec", desktop], ["gtk-launch", os.path.basename(desktop)]):
        if shutil.which(launcher[0]):
            subprocess.Popen(launcher, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            break
    try:
        kf = h.wait(lambda: next((k for k, v in h.windows.items() if k not in known and "firefox" in v["app_id"].lower() and v["kind"] == 0), None), 60, "KDE Firefox")
        h.wait(lambda: h.windows[kf]["img"] is not None, 20, "KDE Firefox Frame")
        h.quiet(kf, 2.0, 20)
        ck.check("Firefox launched by KDE appears", True, f"id {kf} {h.windows[kf]['title']!r} after {time.time() - t0:.1f}s ({launcher[0]})")
        save_png(h.snapshot(kf), os.path.join(args.out, "firefox-6-from-kde.png"))
        h.send(CLOSE_REQUEST, struct.pack("<I", kf))
        h.wait(lambda: kf not in h.windows, 20, "close")
        ck.check("CloseRequest closes KDE's Firefox", True, "")
    except TimeoutError as e:
        ck.check("Firefox launched by KDE appears", False, str(e))

    # Close.
    for wid, name in ((kid, "Konsole"), (fid, "Firefox")):
        if wid is None:
            continue
        t0 = time.time()
        h.send(CLOSE_REQUEST, struct.pack("<I", wid))
        try:
            h.wait(lambda: wid not in h.windows, 20, "WindowClose")
            ck.check(f"CloseRequest -> WindowClose ({name})", True, f"after {time.time() - t0:.2f}s")
        except TimeoutError:
            ck.check(f"CloseRequest -> WindowClose ({name})", False, "")
    gone = False
    for _ in range(100):
        if subprocess.run(["pgrep", "-f", profile], capture_output=True).returncode != 0:
            gone = True
            break
        time.sleep(0.1)
    ck.check("test Firefox process exited", gone, "")

    ck.check("no protocol errors", not h.errors, "; ".join(h.errors[:5]))
    for entry in h.log:
        print("      log:", entry[1:])

    h.conn.close()
    subprocess.run(["systemctl", "--user", "stop", "coh-test.service"], capture_output=True)
    page.shutdown()
    shutil.rmtree(page.page_dir, ignore_errors=True)
    shutil.rmtree(profile, ignore_errors=True)
    failed = [r for r in ck.results if not r[1]]
    print(f"{len(ck.results) - len(failed)}/{len(ck.results)} checks passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
