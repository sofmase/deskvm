"""A person links selected login fields to reviewed aliases for one live lease.

This runs only in the separate vault VM. The local socket has no plaintext API.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import socket
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from channel import Recipient, canonical, seal, write
from providers import BASE, Stop


def select(client, config):
    from picker import choose, title
    print("Vault access for", json.dumps(config["project"]), "· Run", config["run"])
    print("Controller", config["controller"], "· Lease", config["version"])
    print("Direct supplies a password to the command. Brokered allows reads through the vault.")
    client.connect()
    entries = list(client.entries())
    if config["provider"] == "sample":
        from providers import Sample
        if type(client) is not Sample:
            raise ValueError()
        print("Sample values only. No vault account connected.")
        return {alias: Sample.row for alias in config["rules"]}
    # No record ID, alias, login value or account name is saved in this file.
    # A changed record, owner, client or policy needs a new selection.
    def digest(parts):
        return hashlib.sha256(canonical(parts)).hexdigest()
    key = digest([config["pairing"], config["provider"], client.account])
    saved = BASE / ("direct-" + key + ".json")
    links = json.loads(saved.read_text()) if saved.exists() else {}

    def reference(alias, entry):
        return digest([key, alias, entry.uid, entry.revision])

    selected = {}
    if links:
        mode = input("Type review to reuse unchanged choices, forget to remove, or Enter to select again  › ").strip()
        if mode == "forget":
            saved.unlink()
            raise Stop("Forgot this connection. No login delivered.")
        if mode == "review":
            for alias in config["rules"]:
                for e in entries:
                    if e.revision and links.get(digest([key, alias])) == reference(alias, e):
                        selected[alias] = e
                        break
    for alias, rules in sorted(config["rules"].items()):
        print("\nResource", alias)
        for rule in rules:
            print(" ", json.dumps(rule["argv"]), "·", rule["approval"],
                  "· destinations", json.dumps(rule["connect"]),
                  "· Brokered GET " + rule["brokered"]["auth"] if rule.get("brokered") else "· Direct")
        if alias in selected:
            print("Remembered selection. Confirm below.")
            continue
        while True:
            query = input("Find login · * lists all · Enter skips this resource  › ").strip().casefold()
            if not query:
                break
            matches = [(title(e.label) + " · " + title(e.username) + " · " +
                        title(e.sites[0] if e.sites else "no site") + " · " + title(e.uid[-6:]), e)
                       for e in entries]
            options = [(s, e) for s, e in matches if query == "*" or query in s.casefold()]
            if not options:
                print("No matches.")
                continue
            selected[alias] = choose(options, "Select the password field for " + alias)
            break
    if not selected:
        raise Stop("No logins selected.")
    direct = {e.uid for alias,e in selected.items() if any(not r.get("brokered") for r in config["rules"][alias])}
    if any(e.uid in direct and any(r.get("brokered") for r in config["rules"][alias])
           for alias,e in selected.items()):
        raise Stop("Choose different records for Direct and Brokered access.")
    print("\nOnly for this run and controller, up to 15 minutes. Close this window to disconnect.")
    for alias, e in selected.items():
        print(alias, "←", title(e.label), "·", title(e.username), "·", title(e.uid[-6:]))
        for rule in config["rules"][alias]:
            print(" ", json.dumps(rule["argv"]), "·", rule["approval"])
    print("Automatic commands can use a value repeatedly. Ask requires a separate approval each time.")
    decision = input("Type connect for this run, remember to also save these choices, or Enter to cancel  › ").strip()
    if decision not in ("connect", "remember"):
        raise Stop("Canceled.")
    if Path("cancel").exists() or time.time() >= config["expires"]:
        raise Stop("This connection has ended.")
    if decision == "remember":
        write(saved, json.dumps({digest([key, alias]): reference(alias, e)
                                 for alias, e in selected.items() if e.revision}))
    return selected


def issue(client, selected, request, scope, live):
    if set(request) != {"scope", "alias", "recipient", "expires"} or request["scope"] != scope:
        raise ValueError()
    alias, public = request["alias"], request["recipient"]
    expires = request["expires"]
    if (alias not in selected or not re.fullmatch("[a-f0-9]{64}", public)
            or type(expires) is not int or expires > time.time() + 95):
        raise ValueError()
    context = {"purpose": "deskvm-direct-v1", "alias": alias}
    # Test the recipient before asking a provider to resolve the selected entry.
    seal(public, context, {})
    if not live() or expires <= time.time():
        raise ValueError()
    value = client.resolve(selected[alias]).password
    if not live() or expires <= time.time() or not value or "\0" in value:
        raise ValueError()
    return seal(public, context, {"value": value})


def serve(client, config, selected):
    # Runtime and socket live under this request's private XDG_RUNTIME_DIR.
    until = min(config["expires"], int(time.time()) + 900)
    deadline = time.monotonic() + 900
    def live():
        return time.time() < until and time.monotonic() < deadline and not Path("cancel").exists()
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
        server.bind("issuer.sock")
        server.listen(1)
        server.settimeout(.5)
        # The connection check exercises the same envelope without fetching a login.
        check = Recipient({"purpose": "deskvm-self-check"})
        if check.consume(seal(check.public, {"purpose": "deskvm-self-check"}, {"ok": True})) != {"ok": True}:
            raise ValueError()
        if not live():
            raise Stop("This lease ended.")
        write(Path("ready"), str(until))
        print("Connected. Ctrl-C disconnects this run.", flush=True)
        seen = set()
        while live():
            try:
                conn, _ = server.accept()
            except socket.timeout:
                continue
            with conn:
                conn.settimeout(3)
                try:
                    with conn.makefile("rb") as f:
                        request = json.loads(f.readline(2048))
                    if "read" in request:
                        import broker
                        body = broker.read(client, selected, request, config, seen, live)
                        if live():
                            conn.sendall(b"B" + len(body).to_bytes(4, "big") + body)
                    else:
                        rules = config["rules"][request["alias"]]
                        if not rules or any(r.get("brokered") for r in rules):
                            raise ValueError()
                        packet = issue(client, selected, request, config["scope"], live)
                        if live():
                            conn.sendall(packet.encode("ascii"))
                except Stop:
                    raise
                except Exception:
                    # Neither provider errors nor response data belong on the console.
                    continue


def relay():
    # The host only sends a public key, lease binding, approved alias and expiry.
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(35)
        conn.connect("issuer.sock")
        request = json.loads(sys.stdin.buffer.readline(2048))
        conn.sendall(canonical(request) + b"\n")
        with conn.makefile("rb") as f:
            if "read" in request:
                reply = f.read(4*1024*1024 + 6)
                if (len(reply) < 5 or reply[0:1] != b"B"
                        or int.from_bytes(reply[1:5], "big") != len(reply)-5):
                    raise ValueError()
                sys.stdout.buffer.write(reply)
                return
            packet = f.read(8313)
        if not re.fullmatch(b"[a-f0-9]{8312}", packet):
            raise ValueError()
        sys.stdout.buffer.write(packet)


def run(client, config):
    def expire(*_):
        raise Stop("Session expired.")
    signal.signal(signal.SIGALRM, expire)
    signal.alarm(max(1, min(900, config["expires"] - int(time.time()))))
    try:
        serve(client, config, select(client, config))
    finally:
        signal.alarm(0)
        Path("ready").unlink(missing_ok=True)
        Path("issuer.sock").unlink(missing_ok=True)


if __name__ == "__main__":
    try:
        relay()
    except Exception:
        sys.exit(1)
