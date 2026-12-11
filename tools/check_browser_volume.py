"""Exercise browser media migration, atomic rebuild and active VM isolation in a test library."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
from check_workspace_browser import prepare_browser_project


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check(lib, until):
    key, _ = prepare_browser_project(lib)
    cache = lib.root / ".cache"
    prepared, = cache.glob("browser-volume-*")
    pack = cache / "deskvm-workspace-browser-v1.tar"
    media = prepared / "runtime.iso"
    receipt = prepared / "sha256"
    first_inode = media.stat().st_ino
    lib.cli("workspace", "install-browser-runtime", lib.args.browser_pack).check_returncode()
    assert media.stat().st_ino == first_inode

    # Model an existing installation that only has the original verified .tar.
    prepared.rename(lib.root / "previous-runtime")
    prepared.mkdir(mode=0o700)
    interrupted = prepared / "building"
    interrupted.mkdir()
    (interrupted / "partial").write_bytes(b"interrupted preparation")

    def acquire(name, phase="ready"):
        info = lib.rpc(key, "acquire", request_id=name, conversation=name, project="web",
                       profile="offline", ttl_seconds=160)
        ids = {k: info[k] for k in ("session", "run")}
        final = until(lambda: lib.rpc(key, "reconnect", **ids)["workspace"],
                      lambda s: s["phase"] not in ("queued", "preparing"), seconds=115)
        assert final["phase"] == phase, final
        return ids, final

    def run_path(ids):
        return lib.root / ".workspaces" / ids["session"] / "browser-runtime.iso"

    with ThreadPoolExecutor(max_workers=2) as pool:
        (first, state), (second, other_state) = pool.map(acquire, ["first", "second"])
    assert not interrupted.exists()
    shared = receipt.read_text()
    assert digest(media) == digest(run_path(first)) == digest(run_path(second)) == shared
    assert len({p.stat().st_ino for p in (media, run_path(first), run_path(second))}) == 3
    assert all(p.stat().st_mode & 0o222 == 0 for p in (media, run_path(first), run_path(second)))
    lib.rpc(key, "release", **second, version=other_state["version"])

    # Modify one cache block in place. The running VM has an independent clone.
    media.chmod(0o600)
    with media.open("r+b") as damaged:
        damaged.seek(32768)
        old = damaged.read(1)
        damaged.seek(32768)
        damaged.write(bytes([old[0] ^ 255]))
    assert digest(media) != shared and digest(run_path(first)) == shared
    repaired, fixed_state = acquire("repair")
    assert receipt.read_text() == digest(media) == digest(run_path(repaired))
    assert digest(run_path(first)) == shared
    lib.rpc(key, "release", **repaired, version=fixed_state["version"])

    # A good derived volume cannot authorize a damaged source pack.
    with pack.open("r+b") as damaged:
        damaged.write(b"x")
    _, refused = acquire("invalid-pack", "lost")
    assert "checksum" in refused["detail"], refused
    assert lib.cli("workspace", "install-browser-runtime", pack).returncode != 0
    reply = lib.rpc(key, "exec", **first, version=state["version"], operation="still-running",
                    argv=["uname", "-s"], timeout=10)
    assert reply["stdout"].strip() == "Linux"
    lib.rpc(key, "release", **first, version=state["version"])
    print("PASS: concurrent migration from a pack-only installation, interrupted build, cache integrity, "
          "independent read-only media, active VM isolation, and refusal of a damaged pack.")
