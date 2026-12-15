#!/usr/bin/env python3
"""Check the modules linked into the actual network binary."""
import json
import re
import subprocess
import sys
from pathlib import Path

NET = Path(__file__).resolve().parents[1] / "net"
STUN = "github.com/pion/stun/v3"
MINIMUM = {
    STUN: (3, 1, 5),
    "github.com/pion/dtls/v3": (3, 1, 14),
    "github.com/klauspost/compress": (1, 20, 2),
    "google.golang.org/grpc": (1, 83, 1),
    "github.com/gopacket/gopacket": (1, 7, 2),
}


def check_binary(info):
    if info["Path"] != "deskvm/net":
        raise ValueError("expected deskvm/net")
    deps = {d["Path"]: d for d in info["Deps"]}
    for module in ("github.com/pion/dtls/v2", "github.com/pion/stun/v2"):
        if module in deps:
            raise ValueError(f"unexpected legacy module {module}")
    for module, minimum in MINIMUM.items():
        if module not in deps:
            continue
        dep = deps[module]
        version = re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", dep["Version"])
        if "Replace" in dep or not dep.get("Sum") or not version or tuple(map(int, version.groups())) < minimum:
            raise ValueError(f"review {module} {dep['Version']} in the network helper")


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    try:
        check_binary(json.loads(subprocess.check_output(["go", "version", "-m", "-json", binary], cwd=NET)))
    except (ValueError, KeyError) as exc:
        sys.exit(f"deskvm-net: {exc}")
    print("deskvm-net: checked linked modules")
