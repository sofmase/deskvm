"""Interactive personal password managers. This module runs only in the vault VM."""
from dataclasses import dataclass, field
from getpass import getpass
import json
import os
from pathlib import Path
import subprocess
from urllib.parse import urlsplit

BASE = Path.home() / ".local/share/deskvm-vault"


class Stop(Exception):
    """Only fixed public messages belong here."""


def domains(uris):
    result = set()
    for uri in uris:
        try:
            if not isinstance(uri, str) or not uri.isascii() or "\\" in uri or any(c.isspace() for c in uri):
                continue
            u = urlsplit(uri)
            if (u.scheme == "https" and u.hostname and u.username is None
                    and u.port in (None, 443) and u.netloc.lower() in (u.hostname, u.hostname + ":443")):
                result.add(u.hostname)
        except ValueError:
            continue
    return tuple(sorted(result))


@dataclass(frozen=True, repr=False)
class Entry:
    uid: str
    label: str
    sites: tuple
    revision: str
    username: str = ""


@dataclass(repr=False)
class Login:
    user: str = field(repr=False)
    password: str = field(repr=False)


def bitwarden_entry(item):
    if (item.get("type") != 1 or item.get("deletedDate") or item.get("archivedDate") or item.get("reprompt")
            or item.get("viewPassword") is False or item.get("organizationId")
            or not item.get("id") or not item.get("login", {}).get("password")):
        return None
    urls = [u.get("uri") for u in item["login"].get("uris") or []
            if u.get("match") in (None, 0, 1)]
    return Entry(item["id"], item.get("name") or "Untitled", domains(urls),
                 str(item.get("revisionDate") or ""), item["login"].get("username") or "")


class Bitwarden:
    """Call the local official CLI's JSON interface without a listener or shell."""
    def __init__(self):
        self.env = dict(os.environ)
        for key in list(self.env):
            if key.startswith("BW_") or key.startswith("BITWARDENCLI_"):
                del self.env[key]
        self.env["BITWARDENCLI_APPDATA_DIR"] = str(BASE / "bitwarden")
        self.bw = str(BASE / "bw-2026.11.2")

    def call(self, *args, data=b""):
        p = subprocess.run([self.bw, *args], env=self.env, input=data,
                           stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=90)
        if p.returncode:
            raise Stop("Bitwarden could not complete the request. Check the account and try again.")
        return p.stdout.strip()

    def _session(self, key):
        if not key or len(key) > 1024 or not key.isascii() or any(b <= 32 for b in key):
            raise Stop("Bitwarden is locked.")
        self.env["BW_SESSION"] = key.decode("ascii")
        status = json.loads(self.call("status"))
        if status["status"] != "unlocked" or not status.get("userId"):
            raise Stop("Bitwarden is locked.")
        self.account = status["userId"]

    def _email(self):
        email = input("Bitwarden email: ").strip()
        if not email.isprintable() or email.startswith("-") or email.count("@") != 1:
            raise Stop("Enter an email address.")
        password = getpass("Bitwarden master password: ")
        if not password:
            raise Stop("Canceled.")
        try:
            key = self.call("login", email, "--passwordfile", "/dev/stdin", "--raw",
                            "--nointeraction", data=password.encode() + b"\n")
        except (Stop, subprocess.TimeoutExpired):
            raise Stop("Email sign-in was not completed. For extra verification, start again and choose personal API key.") from None
        finally:
            del password
        self._session(key)

    def connect(self):
        status = json.loads(self.call("status"))
        if status["status"] == "unauthenticated":
            print("1  Email and master password")
            print("2  Personal API key (for accounts with an extra challenge)")
            choice = input("Sign in to Bitwarden • 1 or 2, Enter cancels: ").strip()
            if choice == "1":
                return self._email()
            if choice != "2":
                raise Stop("Canceled.")
            print("Enter your personal API key here only.")
            self.env["BW_CLIENTID"] = getpass("Client ID: ").strip()
            self.env["BW_CLIENTSECRET"] = getpass("Client secret: ").strip()
            try:
                self.call("login", "--apikey")
            finally:
                self.env.pop("BW_CLIENTID", None)
                self.env.pop("BW_CLIENTSECRET", None)
        else:
            print("Device linked. Enter your master password to unlock, or leave blank for sign-out options.")
        password = getpass("Unlock Bitwarden • master password: ")
        if not password:
            if input("Type logout to disconnect this Bitwarden client, Enter cancels  › ") == "logout":
                self.call("logout")
                raise Stop("Signed out of Bitwarden in this VM.")
            raise Stop("Canceled.")
        key = self.call("unlock", "--passwordfile", "/dev/stdin", "--raw", data=password.encode()+b"\n")
        del password
        self._session(key)

    def entries(self):
        self.call("sync")
        for item in json.loads(self.call("list", "items")):
            entry = bitwarden_entry(item)
            if entry:
                yield entry

    def resolve(self, entry):
        self.call("sync")
        item = json.loads(self.call("get", "item", entry.uid))
        if bitwarden_entry(item) != entry:
            raise Stop("The login changed or is unavailable. Select it again.")
        login = item["login"]
        return Login(login.get("username") or "", login["password"])

    def close(self):
        try:
            if self.env.get("BW_SESSION"):
                self.call("lock")
        except Exception:
            print("Could not confirm lock. Close the VM and check the provider session.")
        finally:
            self.env.clear()


class Keeper:
    def __init__(self):
        self.params = None

    def connect(self):
        from keepercommander import api
        from keepercommander.__main__ import get_params_from_config
        self.api = api
        self.params = get_params_from_config(str(BASE / "keeper.json"))
        self.params.user = input("Keeper email: ").strip()
        if not self.params.user:
            raise Stop("Canceled.")
        api.login(self.params)
        if not self.params.session_token:
            raise Stop("Keeper is locked.")
        self.account = self.params.user.casefold()

    def read(self, uid):
        from keepercommander import vault
        if not self.api.resolve_record_view_path(self.params, uid):
            return None
        rec = vault.KeeperRecord.load(self.params, uid)
        if isinstance(rec, vault.PasswordRecord):
            user, password, url = rec.login, rec.password, rec.link
        elif isinstance(rec, vault.TypedRecord) and rec.record_type == "login":
            def value(key):
                f = rec.get_typed_field(key)
                return (f.get_default_value(str) or "") if f else ""
            user, password, url = value("login"), value("password"), value("url")
        else:
            return None
        if not password:
            return None
        return (Entry(uid, rec.title or "Untitled", domains([url]), str(rec.revision), user or ""),
                Login(user or "", password))

    def entries(self):
        self.api.sync_down(self.params)
        for uid in self.params.record_cache:
            row = self.read(uid)
            if row:
                yield row[0]

    def resolve(self, entry):
        self.api.sync_down(self.params)
        row = self.read(entry.uid)
        if not row or row[0] != entry:
            raise Stop("The login changed or is unavailable. Select it again.")
        return row[1]

    def close(self):
        if self.params:
            self.params.clear_session()


class Sample:
    """Explicit offline demo. Never a fallback for a real provider."""
    account = "offline"
    row = Entry("sample", "Example login (synthetic)", ("example.org",), "1", "demo@example.org")

    def connect(self):
        print("Offline demo • no provider account or network login")

    def entries(self):
        return [self.row]

    def resolve(self, entry):
        if entry != self.row:
            raise Stop("Select the sample record.")
        return Login("demo@example.org", "deskvm-sample-only")

    def close(self):
        pass


PROVIDERS = {"keeper": Keeper, "bitwarden": Bitwarden, "sample": Sample}
