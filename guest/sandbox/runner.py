#!/usr/bin/python3
"""Execute one argv received on the socket that systemd assigned to this guest service."""
import os
import selectors
import struct
import subprocess
import sys

source = sys.stdin.buffer
sink = sys.stdout.buffer
MAX_REQUEST = 128 * 1024


def receive(size):
    data = source.read(size)
    if len(data) != size:
        raise EOFError("incomplete request")
    return data


def send(kind, data):
    sink.write(kind + struct.pack(">I", len(data)) + data)
    sink.flush()


def run():
    send(b"H", b"deskvm-run/1")
    (size,) = struct.unpack(">I", receive(4))
    if not 1 <= size <= MAX_REQUEST:
        raise ValueError("invalid request size")
    argv = receive(size).split(b"\0")
    if not argv[0]:
        raise ValueError("missing executable")
    with subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, cwd="/workspace",
                          env={"PATH": "/usr/local/bin:/usr/bin:/bin", "HOME": "/workspace", "LANG": "C.UTF-8"}) as child:
        with selectors.DefaultSelector() as streams:
            streams.register(child.stdout, selectors.EVENT_READ, b"O")
            streams.register(child.stderr, selectors.EVENT_READ, b"E")
            while streams.get_map():
                for ready, _ in streams.select():
                    chunk = os.read(ready.fd, 32768)
                    if chunk:
                        send(ready.data, chunk)
                    else:
                        streams.unregister(ready.fd)
        code = child.wait()
    return code if code >= 0 else 128 - code


try:
    code = run()
except (OSError, ValueError, EOFError) as error:
    send(b"E", (str(error) + "\n").encode())
    code = 127 if isinstance(error, FileNotFoundError) else 126
send(b"X", bytes([code]))
