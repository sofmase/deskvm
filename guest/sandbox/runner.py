#!/usr/bin/python3
"""Broker one host command into a separate, restricted systemd cgroup."""
import json
import os
import selectors
import struct
import subprocess
import sys
import time
import uuid

sink = sys.stdout.buffer
MAX_REQUEST = 128 * 1024
PROPERTIES = (
    "NoNewPrivileges=yes", "ProtectSystem=strict",
    "ProtectHome=yes", "PrivateTmp=yes", "PrivateDevices=yes", "PrivateNetwork=yes",
    "ProtectKernelTunables=yes", "ProtectKernelModules=yes", "ProtectControlGroups=yes",
    "ProtectProc=invisible", "RestrictSUIDSGID=yes", "CapabilityBoundingSet=",
    "TasksMax=128", "MemoryMax=1G", "KillMode=control-group", "TimeoutStopSec=1s",
    "RestrictAddressFamilies=AF_UNIX", "InaccessiblePaths=-/run/dbus -/run/systemd/private",
)


def receive(size):
    data = bytearray()
    while len(data) < size:
        more = os.read(0, size - len(data))
        if not more:
            raise EOFError("incomplete request")
        data.extend(more)
    return bytes(data)


def send(kind, data):
    sink.write(kind + struct.pack(">I", len(data)) + data)
    sink.flush()


def unit_state(unit):
    status = subprocess.run(["/usr/bin/systemctl", "show", "--property=ActiveState", "--value", unit],
                            capture_output=True, timeout=2, check=True)
    return status.stdout.strip()


def quiesce(unit, child):
    # Cancellation can arrive while systemd-run is still submitting StartTransientUnit.
    until = time.monotonic() + 3
    while child.poll() is None and unit_state(unit) == b"inactive":
        if time.monotonic() >= until:
            raise RuntimeError("could not confirm the transient service started")
        time.sleep(0.02)
    if unit_state(unit) not in (b"inactive", b"failed"):
        subprocess.run(["/usr/bin/systemctl", "stop", unit], timeout=4, capture_output=True)
    if unit_state(unit) not in (b"inactive", b"failed"):
        raise RuntimeError("guest command has not stopped")


def run():
    send(b"H", b"deskvm-run/1")
    (size,) = struct.unpack(">I", receive(4))
    if not 1 <= size <= MAX_REQUEST:
        raise ValueError("invalid request size")
    argv = receive(size).split(b"\0")
    if not argv[0]:
        raise ValueError("missing executable")
    unit = "deskvm-cmd-" + uuid.uuid4().hex + ".service"
    command = ["/usr/bin/systemd-run", "--quiet", "--pipe", "--wait", "--collect",
               "--expand-environment=no", "--service-type=exec", "--unit=" + unit,
               "--uid=deskvm-runner", "--gid=deskvm-runner", "--working-directory=/workspace"]
    with open("/etc/deskvm-workspace-policy.json", encoding="utf-8") as policy_file:
        policy = json.load(policy_file)
    if not isinstance(policy.get("read_only"), bool):
        raise ValueError("Missing workspace write policy")
    path_policy = "ReadOnlyPaths=/workspace" if policy["read_only"] else "ReadWritePaths=/workspace"
    properties = PROPERTIES
    if argv[0] == b"/usr/local/lib/deskvm/tool_bridge.py":
        if len(argv) < 4 or not argv[1].isdigit() or int(argv[1]) >= len(policy.get("tools", [])):
            raise ValueError("Missing tool policy")
        tool = policy["tools"][int(argv[1])]
        if argv[3:] != [s.encode() for s in tool["argv"]]:
            raise ValueError("Unreviewed tool arguments")
        properties = tuple("RestrictAddressFamilies=AF_UNIX AF_INET" if p == "RestrictAddressFamilies=AF_UNIX" else p for p in properties)
        argv = [b"/usr/bin/python3", b"-I", *argv]
    command.extend("--property=" + prop for prop in (*properties, path_policy))
    search = "/usr/local/bin:/usr/bin:/bin"
    if policy.get("tools"):
        search += ":/opt/deskvm/bin"
    command.extend(["--", "/usr/bin/env", "-i", "--", "PATH=" + search,
                    "HOME=/workspace", "LANG=C.UTF-8"])
    for name, value in policy.get("env", {}).items():
        if (not name.startswith(("APP_", "PROJECT_", "WORKSPACE_"))
                or not name.isascii() or not name.replace("_", "").isalnum()
                or not isinstance(value, str) or "\0" in value):
            raise ValueError("Invalid public workspace setting")
        command.append(name + "=" + value)
    canceled = False
    with subprocess.Popen(command + argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as child:
        with selectors.DefaultSelector() as streams:
            streams.register(0, selectors.EVENT_READ, b"C")
            streams.register(child.stdout, selectors.EVENT_READ, b"O")
            streams.register(child.stderr, selectors.EVENT_READ, b"E")
            while any(k.data != b"C" for k in streams.get_map().values()):
                for ready, _ in streams.select():
                    if ready.data == b"C":
                        if os.read(0, 1) not in (b"", b"C"):
                            raise ValueError("unknown control request")
                        streams.unregister(0)
                        canceled = True
                        quiesce(unit, child)
                    else:
                        chunk = os.read(ready.fd, 32768)
                        if chunk:
                            send(ready.data, chunk)
                        else:
                            streams.unregister(ready.fd)
        code = child.wait(timeout=5)
        quiesce(unit, child)
    send(b"C" if canceled else b"X", bytes([code if code >= 0 else 128 - code]))


try:
    run()
except (OSError, ValueError, EOFError, RuntimeError, subprocess.SubprocessError) as error:
    send(b"F", str(error).encode()[:2048])
