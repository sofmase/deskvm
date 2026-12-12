"""One interactive guest-side use. Do not print, persist or forward plaintext."""
import json
import os
from pathlib import Path
import re
import resource
import tempfile
import shlex
import signal
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from channel import Recipient, root, wait, write


def paste(field, value):
    if not value:
        return
    print("\n" + field + " • select the correct field in Firefox.")
    print("While armed, middle-click the field (Fn-click on a Mac trackpad).")
    if input("Enter to arm for 20 seconds, s to skip  › "):
        return
    # The Apps bridge discards Wayland primary selection offers. Never use
    # the ordinary clipboard as a fallback. Other guest clients may read this.
    # Bound the clipboard owner independently in case this terminal is closed.
    with subprocess.Popen(["timeout", "-k", "1", "20", "wl-copy", "--primary", "--foreground", "--paste-once",
                           "--type", "text/plain;charset=utf-8"], stdin=subprocess.PIPE,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as proc:
        print("Armed • middle-click now.", flush=True)
        try:
            proc.communicate(value.encode("utf-8"), timeout=23)
            if proc.returncode == 124:
                print("Selection expired.")
            elif proc.returncode:
                print("Primary selection unavailable. Nothing copied to the Mac.")
        except subprocess.TimeoutExpired:
            print("Selection expired.")
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=3)


def browser(host, data):
    print("Login for https://" + host + "/")
    print("Check the actual address in Firefox. DeskVM cannot verify the active tab.")
    print("Guest apps or clipboard managers can read an armed field.")
    if input("Type site after verifying the destination, Enter cancels  › ") != "site":
        return
    paste("Username", data["username"])
    paste("Password", data["password"])


def terminal(data):
    print("Enter a command for stdin, or type :env NAME or :file NAME first.")
    print("Only use trusted tools. The command and its children can copy the password.")
    args = shlex.split(input("Command or delivery mode · Enter cancels  › "))
    mode = None
    if args and args[0] in (":env", ":file"):
        if len(args) != 2:
            raise ValueError()
        mode, name = args
        if mode == ":env":
            key = name.upper()
            if (not re.fullmatch(r"[A-Za-z][A-Za-z0-9_]{0,79}", name)
                    or key in {"HOME", "PATH", "LANG", "SHELL", "ENV", "BASH_ENV", "NODE_OPTIONS",
                               "IFS", "PS4", "TMPDIR", "BASHOPTS", "SHELLOPTS", "NODE_EXTRA_CA_CERTS",
                               "CURL_CA_BUNDLE", "SSL_CERT_FILE"}
                    or key.startswith(("PYTHON", "LD_", "DESKVM_", "DYLD_")) or key.endswith("PROXY")):
                raise ValueError()
        elif not re.fullmatch(r"\.?[A-Za-z0-9][A-Za-z0-9_.-]{0,78}", name):
            raise ValueError()
        args = shlex.split(input("Command · Enter cancels  › "))
    if not args or input("Type run to send the value to that command  › ") != "run":
        return
    value = data["password"]
    if mode is None:
        p = subprocess.run(args, input=value.encode(), timeout=90)
    elif mode == ":env":
        p = subprocess.run(args, env={**os.environ, name: value}, timeout=90)
    else:
        with tempfile.TemporaryDirectory(dir="/dev/shm") as home:
            with (Path(home) / name).open("x", encoding="utf-8") as f:
                os.fchmod(f.fileno(), 0o600)
                f.write(value)
            p = subprocess.run(args, env=dict(os.environ, HOME=home), timeout=90)
    print("Command exit code", p.returncode)


def main():
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    path = root(sys.argv[1])
    ctx = json.loads((path / "context").read_text())
    if ctx["id"] != sys.argv[1] or ctx["target"]["kind"] not in ("browser", "terminal"):
        raise ValueError()
    print("DeskVM  /  Waiting for a one-time decision in the vault window…", flush=True)
    receiver = Recipient(ctx)
    write(path / "public", receiver.public)
    packet = wait(path / "packet", 180)
    if time.time() >= ctx["expires"]:
        raise TimeoutError()
    data = receiver.consume(packet)
    write(path / "receipt", "received")
    signal.alarm(150)
    if ctx["target"]["kind"] == "browser":
        browser(ctx["target"]["host"], data)
    else:
        terminal(data)


if __name__ == "__main__":
    try:
        main()
    except (InterruptedError, KeyboardInterrupt, EOFError):
        print("Canceled.")
    except Exception:
        print("Could not finish this request. Check the command or start a fresh request.")
    time.sleep(3)
