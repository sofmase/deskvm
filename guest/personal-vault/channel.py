"""One encrypted delivery between two local guests on a trusted host."""
import hashlib
import json
import os
from pathlib import Path
import re
import time
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from cryptography.hazmat.primitives import hashes


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()


def write(path, value):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(value, encoding="utf-8")
    os.replace(tmp, path)


def wait(path, seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if (path.parent / "cancel").exists():
            raise InterruptedError()
        if path.exists():
            return path.read_text(encoding="utf-8").strip()
        time.sleep(.25)
    raise TimeoutError()


def root(sid):
    if not re.fullmatch("[a-f0-9]{32}", sid):
        raise ValueError()
    return Path(f"/run/user/{os.getuid()}/deskvm-{sid}")


def cipher(key, public, context):
    shared = key.exchange(X25519PublicKey.from_public_bytes(bytes.fromhex(public)))
    return AESGCM(HKDF(algorithm=hashes.SHA256(), length=32, salt=None,
                       info=b"deskvm/vault/1" + canonical(context)).derive(shared))


def seal(public, context, payload):
    ephemeral = X25519PrivateKey.generate()
    iv = os.urandom(12)
    encoded = canonical(payload)
    if len(encoded) > 4096:
        raise ValueError()
    data = cipher(ephemeral, public, context).encrypt(iv, encoded.ljust(4096), canonical(context))
    return (ephemeral.public_key().public_bytes_raw() + iv + data).hex()


class Recipient:
    def __init__(self, context):
        self.context = context
        self.key = X25519PrivateKey.generate()
        self.public = self.key.public_key().public_bytes_raw().hex()

    def consume(self, message):
        key, self.key = self.key, None
        if not key or len(message) != 8312:
            raise ValueError()
        raw = bytes.fromhex(message)
        data = cipher(key, raw[:32].hex(), self.context).decrypt(
            raw[32:44], raw[44:], canonical(self.context))
        return json.loads(data)


def binding(provider, account, uid, target):
    return hashlib.sha256(canonical([provider, account, uid, target["identity"]])).hexdigest()
