#!/usr/bin/env python3
"""Stand-in for guest/deskvm-apps, to test deskvm's Mac side without Wayland.

Run inside a VM started by deskvm: connects to the host on vsock port 7100, opens one window,
draws a test pattern, redraws on resize, logs every input event, and closes on the Mac close
button. Wire protocol: docs/SEAMLESS-APPS.md.
"""
import socket, struct, sys

NAMES = {100: "HostHello", 101: "Configure", 102: "CloseRequest", 103: "Focus", 104: "Key",
         105: "PointerMove", 106: "Button", 107: "Scroll", 108: "Launch", 109: "PointerLeave"}


def msg(kind, payload=b""):
    return struct.pack("<IHH", len(payload) + 4, kind, 0) + payload


def s(text):
    b = text.encode()
    return struct.pack("<I", len(b)) + b


def frame(wid, w, h, scale, shade):
    bw, bh = w * scale, h * scale
    rows = []
    for y in range(bh):
        g = (y * 255 // max(bh - 1, 1)) & 0xFF
        # BGRA premultiplied, opaque; a vertical gradient with a band that moves on each key.
        row = bytes((shade, g, 255 - g, 255)) * bw
        rows.append(row)
    px = b"".join(rows)
    return msg(4, struct.pack("<IIII", wid, bw, bh, 1) + struct.pack("<IIII", 0, 0, bw, bh) + px)


def read_exact(sock, n):
    buf = b""
    while len(buf) < n:
        c = sock.recv(n - len(buf))
        if not c:
            raise EOFError
        buf += c
    return buf


def main():
    sock = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
    sock.connect((2, 7100))
    sock.sendall(msg(1, struct.pack("<I", 1)))
    length, kind, _ = struct.unpack("<IHH", read_exact(sock, 8))
    version, scale = struct.unpack("<II", read_exact(sock, length - 4))
    print(f"HostHello version={version} scale={scale}", flush=True)
    w, h, shade = 640, 400, 0
    sock.sendall(msg(2, struct.pack("<Iii", 1, w, h) + s("Fake guest app") + s("fake")))
    sock.sendall(msg(6, struct.pack("<Iiiii", 1, 300, 200, 0, 0)))
    sock.sendall(frame(1, w, h, scale, shade))
    while True:
        length, kind, _ = struct.unpack("<IHH", read_exact(sock, 8))
        body = read_exact(sock, length - 4)
        name = NAMES.get(kind, kind)
        if kind == 101:
            _, w, h = struct.unpack("<Iii", body)
            print(f"Configure {w}x{h}", flush=True)
            sock.sendall(frame(1, w, h, scale, shade))
        elif kind == 102:
            print("CloseRequest -> closing", flush=True)
            sock.sendall(msg(5, struct.pack("<I", 1)))
            return
        elif kind == 104:
            wid, code, pressed = struct.unpack("<III", body)
            print(f"Key code={code} pressed={pressed}", flush=True)
            if pressed:
                shade = (shade + 60) % 256
                sock.sendall(frame(1, w, h, scale, shade))
        elif kind in (105, 107):
            wid, x, y = struct.unpack("<Idd", body)
            print(f"{name} {x:.1f},{y:.1f}", flush=True)
        elif kind == 108:
            (n,) = struct.unpack("<I", body[:4])
            print(f"Launch {body[4:4 + n].decode()!r}", flush=True)
        else:
            print(f"{name} {struct.unpack('<' + 'I' * (len(body) // 4), body)}", flush=True)


if __name__ == "__main__":
    try:
        main()
    except EOFError:
        print("host closed the connection", file=sys.stderr)
