#!/usr/bin/python3 -I
"""Carry a single GET to the Mac. DNS, grant validation, and TLS run on the Mac."""
import json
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
            with host.makefile("rb") as response:
                shutil.copyfileobj(response,sys.stdout.buffer,65536)
    except OSError:
        print(json.dumps({"ok":False,"error":"The workspace HTTPS route is unavailable."}))
