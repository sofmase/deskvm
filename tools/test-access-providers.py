"""Optional offline vendor compatibility checks. No enrolled files or network calls."""
import argparse
import inspect
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "integrations" / "access"))
import deskvm_access as access


def keeper(root):
    from keeper_secrets_manager_core import SecretsManager
    from keeper_secrets_manager_core.crypto import CryptoUtils
    from keeper_secrets_manager_core.dto.dtos import Record
    from keeper_secrets_manager_core.storage import FileKeyValueStorage
    from importlib.metadata import version

    config = root / "ksm-config.json"
    config.write_text("{}")
    config.chmod(0o600)
    value = secrets.token_hex(16)
    key = secrets.token_bytes(32)
    uid = "_example"
    payload = {"type": "login", "title": "Test only",
               "fields": [{"type": "password", "value": [value]}]}
    encrypted = CryptoUtils.encrypt_aes(json.dumps(payload).encode(), key)
    record = Record({"recordUid": uid, "data": encrypted}, key)
    # Use the actual record decoder and field selector. Stub the network client only.
    inspect.signature(SecretsManager).bind(config=FileKeyValueStorage(str(config)))
    inspect.signature(SecretsManager.get_secrets).bind(None, uids=[uid])
    with patch("keeper_secrets_manager_core.SecretsManager", autospec=True) as factory:
        factory.return_value.get_secrets.return_value = [record]
        assert access.resolve(root, {"provider": "keeper", "record": uid}) == value
        factory.return_value.get_secrets.assert_called_once_with(uids=[uid])
    print("Keeper SDK", version("keeper-secrets-manager-core"), "synthetic record passed")


def bitwarden(root, executable):
    # Exercise the installed CLI's parser only. Never supply a token or load user config.
    def cli(*args):
        return subprocess.check_output([str(executable), *args], cwd=root,
                                       env={"HOME": str(root)}, timeout=10, text=True)
    version = cli("--version").strip()
    help_text = cli("secret", "get", "--help")
    assert "secret get" in help_text and "json" in help_text
    print(version, "secret get contract passed")
    # Exercise the subprocess adapter with a fixture that checks its own arguments.
    stub = root / "bws"
    stub.write_text("""#!/bin/sh
set -eu
test "$#" = 3 && test "$1" = secret && test "$2" = get && test "$3" = sample || exit 2
test "$BWS_ACCESS_TOKEN" = synthetic
printf '%s\\n' '{"id":"sample","value":"fixture-only"}'
""")
    stub.chmod(0o700)
    token = root / "bws-token"
    token.write_text("synthetic")
    token.chmod(0o600)
    assert access.resolve(root, {"provider": "bitwarden", "record": "sample"}) == "fixture-only"
    print("Bitwarden subprocess fixture passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bws", type=Path, help="path to a verified bws executable")
    parser.add_argument("--keeper", action="store_true", help="requires keeper-secrets-manager-core")
    options = parser.parse_args()
    if not (options.bws or options.keeper):
        parser.error("select --bws and/or --keeper")
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as tmp:
        if options.keeper:
            keeper(Path(tmp))
        if options.bws:
            bitwarden(Path(tmp), options.bws.resolve(strict=True))
