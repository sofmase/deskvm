#!/usr/bin/env python3
"""Check the actual network binary and the scope of the temporary NetBird adapter."""
import json
import re
import subprocess
import sys
from pathlib import Path

NET = Path(__file__).resolve().parents[1] / "net"
STUN = "github.com/pion/stun/v3"
TRANSPORT = "github.com/pion/transport/v4"
ADAPTER = "./third_party/pion-transport-compat"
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
    transport = deps.get(TRANSPORT, {})
    if (deps.get(STUN, {}).get("Version") != "v3.1.7"
            or transport.get("Version") != "v4.1.0"
            or transport.get("Replace", {}).get("Path") != ADAPTER):
        raise ValueError("review NetBird compatibility when changing STUN or transport")


def check_imports(lines):
    allowed = {TRANSPORT, TRANSPORT + "/stdnet", TRANSPORT + "/utils/xor"}
    seen = set()
    for line in lines:
        package, *imports = line.split()
        for name in imports:
            if name == TRANSPORT or name.startswith(TRANSPORT + "/"):
                if package != STUN or name not in allowed:
                    raise ValueError(f"unreviewed import of {name} from {package}")
                seen.add(name)
    if seen != allowed:
        raise ValueError("STUN imports changed, review removal of the NetBird adapter")


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    try:
        check_binary(json.loads(subprocess.check_output(["go", "version", "-m", "-json", binary], cwd=NET)))
        listing = subprocess.check_output(
            ["go", "list", "-mod=readonly", "-deps", "-f", '{{.ImportPath}} {{join .Imports " "}}', "."],
            cwd=NET, text=True,
        )
        check_imports(listing.splitlines())
    except (ValueError, KeyError) as exc:
        sys.exit(f"deskvm-net: {exc}")
    print("deskvm-net: checked linked modules and STUN transport imports")
