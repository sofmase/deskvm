"""Exercise DeskVM's actual personal recovery alert with an isolated Debian fixture."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import shlex
import socket
import subprocess
import tempfile
import time

NAME = "resume-qa"
STATE = "suspended.vzvmsave"
COMPANIONS = ("disk", "efi-vars", "machine-id", "vm.conf", "seed.iso", "ssh_key", "ssh_key.pub")
# This unsaved buffer and its randomly generated token exist only in the
# running process. Its abstract Linux socket vanishes when the guest reboots.
EDITOR = """import os, socket
text = b'unsaved draft ' + os.urandom(24).hex().encode()
server = socket.socket(socket.AF_UNIX)
server.bind(bytes(1) + b'deskvm-draft')
server.listen()
while True:
    client, _ = server.accept()
    with client:
        client.sendall(text)
"""
READ = """import socket
s = socket.socket(socket.AF_UNIX)
try:
    s.connect(bytes(1) + b'deskvm-draft')
except ConnectionRefusedError:
    print('no draft')
else:
    print(s.recv(1024).decode())
"""


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def hashes(folder):
    return {file: digest(folder / file) for file in (*COMPANIONS, STATE)}


def press_return(process):
    # Deliver Return to this fixture's own NSApplication and its default button.
    assert process.poll() is None
    api = ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
    api.CGEventCreateKeyboardEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint16, ctypes.c_bool]
    api.CGEventCreateKeyboardEvent.restype = ctypes.c_void_p
    api.CGEventPostToPid.argtypes = [ctypes.c_int, ctypes.c_void_p]
    api.CGEventPostToPid.restype = None
    api.CFRelease.argtypes = [ctypes.c_void_p]
    api.CFRelease.restype = None
    for down in (True, False):
        event = api.CGEventCreateKeyboardEvent(None, 36, down)
        assert event
        api.CGEventPostToPid(process.pid, event)
        api.CFRelease(event)


def until(read, predicate, seconds=60):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            value = read()
            if predicate(value):
                return value
        except (subprocess.SubprocessError, ConnectionError, FileNotFoundError) as error:
            value = type(error).__name__
        time.sleep(.3)
    raise TimeoutError(f"Last observation: {str(value)[:190]}")


def check_apps(binary, env, pack, ssh, control):
    assert digest(pack) == "4cdf14bea9d81bf6c0037675bd9d8adeabdb19b110f839b212909960479df4e8"
    install = ("set -e; mkdir -p /tmp/browser; cd /tmp/browser; tar xf - debs; "
               "sudo -n dpkg -i debs/*.deb > install.log")
    with pack.open("rb") as archive:
        subprocess.run([binary, "ssh", NAME, install], env=env, stdin=archive,
                       check=True, timeout=90)
    until(lambda: control("apps " + NAME), lambda v: ": connected," in v)
    assert "apps mode" in control("mode " + NAME + " apps")
    profile = "/tmp/qa-firefox"
    ssh(f"mkdir -p {profile} ~/qa-project; echo 'print(42)' > ~/qa-project/__main__.py")
    script = """set -eu
cd "$HOME"
echo "$$" > build.pid
python3 -m compileall -q qa-project
touch compiling
while [ ! -f continue-build ]; do sleep .2; done
python3 -m zipapp qa-project -o qa.pyz
python3 qa.pyz > built
while [ ! -f close-terminal ]; do sleep .2; done
"""
    ssh("printf %s " + shlex.quote(script) + " > /tmp/build.sh")
    assert "launched" in control(f"app {NAME} foot --title=QA-Builder sh /tmp/build.sh")
    until(lambda: ssh("test -e compiling && cat build.pid"), str.isdigit)
    assert "launched" in control(f"app {NAME} firefox-esr --no-remote --profile {profile} about:blank")

    def windows():
        return {row.split("\t")[0]: row for row in control("apps " + NAME).splitlines() if "\t" in row}

    def ids(rows, title):
        return {i for i, text in rows.items() if title.lower() in text.lower()}

    both = until(windows, lambda rows: ids(rows, "Firefox") and ids(rows, "QA-Builder"))
    terminal, = ids(both, "QA-Builder")
    for window in ids(both, "Firefox"):
        assert "close asked" in control(f"close {NAME} {window}")
    remaining = until(windows, lambda rows: not ids(rows, "Firefox"))
    assert terminal in remaining
    ssh('kill -0 "$(cat build.pid)" && touch continue-build')
    until(lambda: ssh("cat built"), lambda v: v == "42")
    assert terminal in windows()
    print("PASS: closing Firefox preserved the terminal build process and its finished application")
    ssh("touch close-terminal")
    until(windows, lambda rows: terminal not in rows)
    assert "desktop mode" in control("mode " + NAME + " desktop")


def check(binary, template, root, browser_pack):
    cache = root / ".cache"
    cache.mkdir()
    subprocess.run(["cp", "-c", template, cache / "deskvm-debian13-desktop-v2-arm64.qcow2"], check=True)
    env = dict(os.environ, DESKVM_ROOT=str(root), DESKVM_UI_TEST="1")
    guest = root / NAME
    memory = guest / STATE

    def command(*args, timeout=60):
        return subprocess.run([binary, *args], env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, text=True, timeout=timeout, check=True).stdout.strip()

    def control(line):
        with socket.socket(socket.AF_UNIX) as sock:
            # Network helper startup alone can wait ten seconds for its socket.
            sock.settimeout(30 if line.startswith("start ") else 10)
            sock.connect(str(root / ".deskvm.sock"))
            sock.sendall((line + "\n").encode())
            return sock.makefile().read().strip()

    def ui(action="inspect", **params):
        response = json.loads(control("workspace-ui " + json.dumps(dict(action=action, **params))))
        assert response["ok"], response
        return response["result"]

    def ssh(script):
        return command("ssh", NAME, script, timeout=8)

    def boot():
        return until(lambda: ssh("cat /proc/sys/kernel/random/boot_id"), lambda v: len(v) == 36, 100)

    def draft():
        return ssh("python3 -c " + shlex.quote(READ))

    def status():
        return control("status " + NAME)

    def suspend():
        assert control("suspend " + NAME) == "suspending"
        until(status, lambda v: v == "suspended")
        assert memory.stat().st_size > 4096

    def fail_resume():
        # Move the genuine save aside, present a truncated copy, then restore
        # the original only after the failed VM and its file handles retire.
        saved = root / "complete-save"
        memory.rename(saved)
        with saved.open("rb") as source:
            memory.write_bytes(source.read(4096))
        bad = digest(memory)
        result = control("start " + NAME)
        assert result == "starting", result
        until(status, lambda v: "recovery available" in v, 45)
        assert (guest / "resume-error").is_file() and digest(memory) == bad
        assert "Open the VM in the library" in control("start " + NAME)
        assert not list(guest.glob("recovery-*"))
        saved.replace(memory)
        print("PASS: failed macOS restore kept the failed save and required an explicit recovery choice")

    def answer(title):
        assert control("select " + NAME) == "ok"
        assert control("show-library") == "ok"
        def target():
            view = control("dump")
            return {"key": " key=true " in view, "resume": "(Resume)" in view and "(Resume) disabled" not in view}
        until(target, lambda state: state["key"] and state["resume"], 12)
        assert ui()["modal"] is None
        press_return(process)
        dialog = until(lambda: ui()["modal"], bool, 10)
        assert {"Retry resume", "Cancel", "Start from saved files"} <= set(dialog["buttons"]), dialog
        message = " ".join(dialog["text"])
        assert NAME in message and "unsaved work" in message and "Only files saved" in message, message
        ui("answer", window=dialog["window"], button=title)
        until(lambda: ui()["modal"], lambda value: value is None, 12)

    with (root / "personal.log").open("w") as log:
        process = subprocess.Popen([binary, "gui"], env=env, stdout=log, stderr=log)
        try:
            until(lambda: control("list"), lambda _: True, 15)
            command("create", NAME, "--distro", "debian", "--cpus", "2", "--memory", "4", "--disk", "12", timeout=120)
            assert control("start " + NAME) == "starting"
            original = boot()
            if browser_pack:
                check_apps(binary, env, browser_pack, ssh, control)
            ssh("printf 'saved document' > ~/saved.txt && sync")
            ssh("nohup python3 -c " + shlex.quote(EDITOR) + " </dev/null >/dev/null 2>&1 &")
            buffer = until(draft, lambda v: v.startswith("unsaved draft "))
            suspend()
            print("PASS: saved file and unsaved process buffer present before suspension")
            before = hashes(guest)
            fail_resume()
            answer("Cancel")
            assert "recovery available" in status()
            assert hashes(guest) == before and not list(guest.glob("recovery-*"))
            print("PASS: native Cancel kept the full original set byte-for-byte")
            answer("Retry resume")
            assert boot() == original and draft() == buffer
            assert ssh("cat ~/saved.txt") == "saved document"
            assert not (guest / "resume-error").exists() and not memory.exists()
            print("PASS: native Retry restored the original boot and unsaved process buffer")
            suspend()
            before = hashes(guest)
            fail_resume()
            answer("Start from saved files")
            assert boot() != original
            assert ssh("cat ~/saved.txt") == "saved document" and draft() == "no draft"
            [recovery] = guest.glob("recovery-*")
            assert recovery.stat().st_mode & 0o777 == 0o700
            assert hashes(recovery) == before
            assert not memory.exists() and not (guest / "resume-error").exists()
            print("PASS: explicit disk boot recovered saved files and retained the exact matched set in a private folder")

            # Retire the disk boot before reusing its identity. Restore a copy
            # of the recovery set to prove its RAM and devices actually match.
            control("quit")
            process.wait(timeout=70)
            restored = root / "restored"
            restored.mkdir()
            subprocess.run(["cp", "-cR", recovery, restored / NAME], check=True)
            root = restored
            env["DESKVM_ROOT"] = str(restored)
            process = subprocess.Popen([binary, "gui"], env=env, stdout=log, stderr=log)
            until(lambda: control("list"), lambda v: NAME in v, 15)
            assert control("start " + NAME) == "starting"
            assert boot() == original and draft() == buffer
            assert ssh("cat ~/saved.txt") == "saved document"
            assert hashes(recovery) == before
            print("PASS: a private clone of the archived set restored the original boot, document and in-memory draft")
        except Exception:
            for record in (guest / "deskvm.log", root / "personal.log"):
                if record.is_file():
                    print(record.name, record.read_text(errors="replace")[-1200:])
            raise
        finally:
            if process.poll() is None:
                try:
                    control("quit")
                    process.wait(timeout=60)
                except (ConnectionError, FileNotFoundError, TimeoutError, subprocess.TimeoutExpired):
                    process.kill()
                    process.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--desktop-template", type=Path, required=True)
    parser.add_argument("--browser-pack", type=Path, help="Also test Firefox alongside a live terminal build")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-resume-", dir="/tmp") as scratch:
        check(options.binary.resolve(strict=True), options.desktop_template.resolve(strict=True),
              Path(scratch), options.browser_pack)
