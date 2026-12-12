"""The record picker and consent prompt run inside the separate vault guest."""
import os
from pathlib import Path
import json
import resource
import signal
import sys
import time
import unicodedata

sys.path.insert(0, str(Path(__file__).resolve().parent))
from channel import binding, root, seal, wait, write
from providers import BASE, PROVIDERS, Stop


def title(value):
    # Never interpret terminal controls, directional overrides or line breaks from a record.
    return "".join(c if c.isprintable() and unicodedata.category(c)[0] != "C" else " "
                   for c in value)[:72]


def allowed(entry, target):
    return target["kind"] == "terminal" or (
        target["kind"] == "browser" and target["host"] in entry.sites)


def choose(options, description):
    if not options:
        raise Stop("No matching choices. Use an HTTPS login with the exact browser start host.")
    page = 0
    while True:
        print("\n" + description)
        rows = options[page:page + 8]
        for n, (label, _) in enumerate(rows, 1):
            print(f"  {n}   {label}")
        choice = input("Number  •  n next  •  p previous  •  Enter cancels  › ").strip()
        if not choice:
            raise Stop("Canceled.")
        if choice == "n" and page + 8 < len(options):
            page += 8
        elif choice == "p":
            page = max(0, page - 8)
        elif choice in [str(i + 1) for i in range(len(rows))]:
            return rows[int(choice) - 1][1]


def describe(target):
    return f'{title(target["label"])}  [{target["name"]}]  {target["host"] or "Terminal"}'


def run(path, config, client):
    provider = config["provider"]
    client.connect()
    targets = config["targets"]
    fixed = targets[0] if config["workspace_first"] else None
    store = BASE / "links.json"
    links = set(json.loads(store.read_text())) if store.exists() else set()

    def linked(entry, target):
        return binding(provider, client.account, entry.uid, target) in links

    if fixed:
        print("\nChoose a login for", describe(fixed))
    print("Loading personal logins…")
    entries = [e for e in client.entries() if not fixed or allowed(e, fixed)]
    if not entries:
        raise Stop("No eligible logins. Browser workspaces require an exact HTTPS site match.")
    while True:
        query = input("Find login (Enter for all)  › ").strip().casefold()
        matches = [e for e in entries if query in title(e.label).casefold()
                   or query in title(e.username).casefold() or any(query in h for h in e.sites)]
        if matches:
            break
        print("No matches. Try another search or Ctrl-C to cancel.")
    def row(entry):
        star = any(linked(entry, t) for t in targets)
        host = title(entry.sites[0]) if entry.sites else "terminal only"
        who = ("  ·  " + title(entry.username)) if entry.username else ""
        return ("★ " if star else "  ") + title(entry.label) + who + "  ·  " + host
    entry = choose(sorted(((row(e), e) for e in matches),
                          key=lambda r: (not r[0].startswith("★"), r[0].casefold())),
                   "Select one login   ★ remembered")
    if fixed:
        selection = "0"
    else:
        options = [(("★ " if linked(entry, t) else "  ") + describe(t), str(i))
                   for i, t in enumerate(targets) if allowed(entry, t)]
        options.sort(key=lambda item: not item[0].startswith("★"))
        if entry.sites:
            options.append(("+ New browser…", "browser"))
        options.append(("+ New terminal…", "terminal"))
        selection = choose(options, "Open in workspace")
    write(path / "selection", selection)
    print("Waiting for the workspace. For a new workspace, confirm its settings on the Mac.")
    offer = json.loads(wait(path / "offer", 420))
    context = offer["context"]
    target = context["target"]
    if context["id"] != path.name.removeprefix("deskvm-") or not allowed(entry, target):
        raise Stop("This login does not match the destination.")
    if selection.isdigit() and target != targets[int(selection)]:
        raise Stop("The workspace changed. Try again.")
    if not selection.isdigit() and selection != target["kind"]:
        raise Stop("Unexpected workspace type.")
    key = binding(provider, client.account, entry.uid, target)
    fields = "username and password" if target["kind"] == "browser" else "password only"
    print("\n" + row(entry), " → ", describe(target))
    print("Share once •", fields, "• the destination VM can read and retain these values.")
    print("A remembered choice still requires approval each time.")
    if key in links:
        print("Type forget to unlink without sending.")
    else:
        print("Type remember to use once and remember this pairing.")
    decision = input("Type use to allow once, or Enter to cancel  › ").strip()
    if decision == "forget" and key in links:
        links.remove(key)
        write(store, json.dumps(sorted(links)))
        raise Stop("Unlinked. No login sent.")
    if decision not in ("use", "remember"):
        raise Stop("Canceled.")
    if time.time() >= context["expires"] or (path / "cancel").exists():
        raise Stop("Request expired.")
    login = client.resolve(entry)
    payload = {"password": login.password}
    if target["kind"] == "browser":
        payload["username"] = login.user
    packet = seal(offer["public"], context, payload)
    if time.time() >= context["expires"]:
        raise Stop("Request expired.")
    write(path / "packet", packet)
    if wait(path / "receipt", 25) != "received":
        raise Stop("Delivery uncertain. Check the destination before trying again.")
    if decision == "remember":
        links.add(key)
        write(store, json.dumps(sorted(links)))
    print("Received in", describe(target), "• finish there.")


def main():
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    path = root(sys.argv[1])
    def expire(*_):
        raise TimeoutError()
    signal.signal(signal.SIGALRM, expire)
    signal.alarm(900)
    config = json.loads((path / "config").read_text())
    print("\033[3J\033[2J\033[H\033[1;36mDeskVM Vault   /   " + config["provider"].capitalize() + "\033[0m")
    print("Ready for one request. Ctrl-C cancels. Session ends in 15 minutes.")
    client = PROVIDERS[config["provider"]]()
    try:
        if config.get("mode") == "direct":
            import issuer
            issuer.run(client, config)
        else:
            run(path, config, client)
    except Stop as e:
        print(e, flush=True)
    except (InterruptedError, KeyboardInterrupt, EOFError):
        print("Canceled.")
    except TimeoutError:
        print("Session expired. Check the destination before retrying.")
    except Exception:
        print("Vault unavailable. Check sign-in, network and provider compatibility.")
    finally:
        signal.alarm(0)
        try:
            client.close()
        finally:
            write(path / "closed", "closed")
    time.sleep(3)


if __name__ == "__main__":
    main()
