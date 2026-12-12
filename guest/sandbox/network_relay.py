#!/usr/bin/python3 -I
"""Relay one approved read or a command-bound duplex connection."""
import json
import os
import select
import shutil
import socket
import sys

line=sys.stdin.buffer.readline(8193)
if len(line)<=8192 and line.endswith(b"\n"):
    try:
        with socket.socket(socket.AF_VSOCK,socket.SOCK_STREAM) as host:
            host.settimeout(115)
            host.connect((socket.VMADDR_CID_HOST,7110))
            host.sendall(line)
            if json.loads(line).get("connect") is True:
                while True:
                    ready, _, _ = select.select([host, 0], [], [], 95)
                    if not ready:
                        break
                    if host in ready:
                        data = host.recv(65536)
                        if not data:
                            break
                        sys.stdout.buffer.write(data)
                        sys.stdout.buffer.flush()
                    if 0 in ready:
                        data = os.read(0, 65536)
                        if not data:
                            break
                        host.sendall(data)
            else:
                with host.makefile("rb") as response:
                    shutil.copyfileobj(response,sys.stdout.buffer,65536)
    except (OSError, ValueError, AttributeError):
        print(json.dumps({"ok":False,"error":"The workspace HTTPS route is unavailable."}))
