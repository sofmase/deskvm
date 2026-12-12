"""One interactive guest-side use. Do not print, persist or forward plaintext."""
import json
import os
from pathlib import Path
import resource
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
    print("Run one trusted local command. Its standard input receives the password field.")
    print("Choose a program that will not echo, log or save the input. No shell expansion.")
    args = shlex.split(input("Command, or Enter to cancel  › "))
    if not args or input("Type run to send the value to that command  › ") != "run":
        return
    # A shell, command string, temp file or environment variable never holds the value.
    p = subprocess.run(args, input=data["password"].encode(), timeout=90)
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
