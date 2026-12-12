#!/bin/sh
# Runs as the login user inside a dedicated Debian guest. No vault login here.
set -eu
umask 077
base="$HOME/.local/share/deskvm-vault"
mkdir -p "$base"
exec 8>"$base/setup.lock"
flock -w 30 8
packages=''
python3 -I -c 'from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey' 2>/dev/null || packages='python3-cryptography'
case "$1" in
    keeper) test -f "$base/kc-18.1.12/.ready" || packages="$packages python3-venv python3-dev gcc libc6-dev" ;;
    bitwarden|terminal|sample) ;;
    browser) command -v wl-copy >/dev/null || packages="$packages wl-clipboard" ;;
    *) exit 2 ;;
esac
if [ -n "$packages" ]; then
    sudo -n env DEBIAN_FRONTEND=noninteractive sh -ec '
        mkdir -p /var/lib/deskvm
        exec 9>/var/lib/deskvm/apt.lock
        flock -w 180 9
        apt-get -o Acquire::Retries=2 -q update
        apt-get -q -y --no-install-recommends -o DPkg::Lock::Timeout=120 install "$@"
    ' sh $packages >&2
fi
case "$1" in
    bitwarden)
        python3 -I - "$base" <<'PY'
from pathlib import Path
import hashlib, io, os, sys, urllib.request, zipfile
dest = Path(sys.argv[1]) / "bw-2026.11.2"
if not dest.exists():
    url = "https://github.com/bitwarden/clients/releases/download/cli-v2026.11.2/bw-oss-linux-arm64-2026.11.2.zip"
    with urllib.request.urlopen(url, timeout=90) as stream:
        data = stream.read(55000000)
    if hashlib.sha256(data).hexdigest() != "77edb199cba34305152e1d145704d44d64e175870c67872a054ab4e041e48ebb":
        raise ValueError("Bitwarden CLI digest mismatch")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        exe = archive.read("bw")
    tmp = dest.with_suffix(".part")
    tmp.write_bytes(exe)
    tmp.chmod(0o700)
    os.replace(tmp, dest)
PY
        "$base/bw-2026.11.2" --version | grep -Fx 2026.11.2 >/dev/null
        ;;
    keeper)
        kc="$base/kc-18.1.12"
        if ! test -f "$kc/.ready"; then
            python3 -m venv "$kc"
            "$kc/bin/python" -I -m pip --disable-pip-version-check install 'https://files.pythonhosted.org/packages/60/6e/18aff45dca0f76cd767ec75879235ea7f465d480adde5cce591b4ff24eda/keeper_mlkem-1.0.2.tar.gz#sha256=52f472df2c7ebcad64770cdfbc1321bb4014009ec32f731a3faa2afd4870d837' >&2
            "$kc/bin/python" -I -m pip --disable-pip-version-check install --only-binary=:all: 'https://files.pythonhosted.org/packages/4d/fe/9721695da93130193c6743627a89acee7c41c7414fe888947a7ce7fe6891/keepercommander-18.1.12-py3-none-any.whl#sha256=7481e84b4d8eecaf849aa12de58a88ea8eb2104741894e742ae64abf0725ca5a' >&2
            "$kc/bin/python" -I -c 'from keepercommander import api, vault; from keepercommander.__main__ import get_params_from_config'
            touch "$kc/.ready"
        fi
        ;;
esac
echo ready
