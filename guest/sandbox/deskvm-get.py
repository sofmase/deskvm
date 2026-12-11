#!/usr/bin/python3 -I
"""Read one approved HTTPS resource over the workspace's isolated host channel."""
import json
import os
import socket
import sys
from urllib.parse import urlsplit


def read_resource():
    if len(sys.argv) != 2:
        raise ValueError("usage: deskvm-get https://HOST/path")
    url = urlsplit(sys.argv[1])
    if url.scheme != "https" or not url.hostname or url.username is not None or url.password is not None or url.port not in (None,443) or url.fragment:
        raise ValueError("choose an HTTPS URL on port 443 without credentials or a fragment")
    request = dict(ticket=os.environ.get("DESKVM_HTTPS_TICKET",""),
                   host=url.hostname, path=(url.path or "/") + ("?"+url.query if url.query else ""))
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.settimeout(36)
        connection.connect("/run/deskvm-https.sock")
        connection.sendall(json.dumps(request).encode()+b"\n")
        with connection.makefile("rb") as source:
            reply=json.loads(source.readline(8192))
            if not reply["ok"]:
                raise ValueError(reply["error"])
            size=reply["bytes"]
            if not 0<=size<=4*1024*1024:
                raise ValueError("invalid response size")
            data=source.read(size)
            if len(data)!=size or source.read(1):
                raise ValueError("incomplete response")
            sys.stdout.buffer.write(data)


if __name__=="__main__":
    try:
        read_resource()
    except (OSError,ValueError,KeyError) as error:
        print(f"deskvm-get: {error}",file=sys.stderr)
        sys.exit(1)
