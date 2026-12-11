"""Probe command/browser VM checkpoints in separate processes and isolated roots.

This exercises a development-only primitive, not the production Park/Resume
lifecycle. Repeated restore is intentional here; a public lifecycle must consume
the checkpoint generation when its restored state becomes usable.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

PAGE = """<!doctype html><meta charset="utf-8"><title>Parking 0</title>
<style>button{width:100vw;height:100vh;font:60px sans-serif}body{margin:0}</style>
<button onclick="document.title='Parking '+(++count);this.textContent='Parking '+count">Parking 0</button>
<script>let count=0;document.addEventListener('keydown',e=>{
if(e.code==='KeyH')document.title='Parking '+count+' key:'+e.key})</script>"""


def check(args, kind):
    with tempfile.TemporaryDirectory(prefix="dvm-checkpoint-") as temporary:
        root = Path(temporary)
        cache = root / ".cache"
        cache.mkdir()
        env = dict(os.environ, DESKVM_ROOT=str(root), DESKVM_PARKING_PROBE="1")
        env.pop("DESKVM_PARKING_PROBE_DELAY_EXIT", None)
        if args.delayed_teardown:
            env["DESKVM_PARKING_PROBE_DELAY_EXIT"] = "1"

        def call(*command, denied=False):
            start = time.monotonic()
            result = subprocess.run([str(args.binary), *map(str, command)], env=env,
                                    text=True, capture_output=True, timeout=240)
            print(kind, command[:3], result.returncode, round(time.monotonic() - start, 2),
                  result.stderr[-1000:], flush=True)
            if denied:
                assert result.returncode != 0, result.stdout
                return result.stderr
            assert result.returncode == 0, (result.stdout, result.stderr)
            return json.loads(result.stdout) if result.stdout.strip() else None

        unenabled = dict(env)
        unenabled.pop("DESKVM_PARKING_PROBE")
        denied = subprocess.run([str(args.binary), "workspace", "probe-parking", "save",
                                 str(root / "checkpoint"), "-", kind], env=unenabled,
                                text=True, capture_output=True, timeout=15)
        assert denied.returncode != 0 and "not an available workspace lifecycle" in denied.stderr
        assert not (root / ".sandboxes").exists()
        subprocess.run(["cp", "-c", args.template, cache / "deskvm-debian13-base-arm64.qcow2"], check=True)
        if kind == "browser":
            subprocess.run(["cp", "-c", args.desktop_template,
                            cache / "deskvm-debian13-desktop-v2-arm64.qcow2"], check=True)
            call("workspace", "install-browser-runtime", args.browser_pack)
        project = root / "project"
        project.mkdir()
        (project / "index.html").write_text(PAGE)
        for git_args in (["init", "-q"], ["add", "."],
                         ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                          "commit", "-qm", "Baseline"]):
            subprocess.run(["git", "-C", str(project), *git_args], check=True)
        baseline = call("project", "preview", project, "HEAD")["baseline"]
        call("project", "save", project, "HEAD", baseline)
        checkpoint = root / "checkpoint"
        saved = call("workspace", "probe-parking", "save", checkpoint, baseline, kind)
        if args.delayed_teardown:
            assert saved["setup_handshake_retries"] > 0, saved
            assert saved["guards_verified"], saved
        before_manifest = (checkpoint / "manifest.json").read_bytes()
        error = call("workspace", "probe-parking", "restore-broken", checkpoint, "-", kind, denied=True)
        assert (checkpoint / "manifest.json").read_bytes() == before_manifest
        handshake = None
        if kind == "browser":
            handshake = call("workspace", "probe-parking", "restore-stale-fence", checkpoint, "-", kind, denied=True)
            assert "rejected the stale controller" in handshake and "stale_or_busy" in handshake, handshake
        restored = call("workspace", "probe-parking", "restore", checkpoint, "-", kind)
        assert restored["after"] == saved["before"], (saved, restored)
        if kind == "browser":
            assert "Parking 1" in restored["browser_title"] and "Parking 2" in restored["continued_title"]
            assert "Parking 2 key:h" in restored["released_modifier_title"], restored
        assert (checkpoint / "manifest.json").read_bytes() == before_manifest
        for name, part in json.loads(before_manifest)["parts"].items():
            with (checkpoint / name).open("rb") as stream:
                assert hashlib.file_digest(stream, "sha256").hexdigest() == part["sha256"], name
        missing, held = checkpoint / "machine-id", checkpoint / "identity-held"
        missing.rename(held)
        call("workspace", "probe-parking", "restore", checkpoint, "-", kind, denied=True)
        held.rename(missing)
        print("PASS", kind, "separate-process restore; original checkpoint preserved after failed attempts", flush=True)
        return dict(kind=kind, delayed_teardown=args.delayed_teardown, saved=saved, restored=restored,
                    failed_attempt=error.strip(), failed_handshake=handshake)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--template", type=Path, required=True)
    parser.add_argument("--desktop-template", type=Path)
    parser.add_argument("--browser-pack", type=Path)
    parser.add_argument("--kind", choices=["commands", "browser"], action="append")
    parser.add_argument("--results", type=Path)
    parser.add_argument("--delayed-teardown", action="store_true", help="Hold each test supervisor for 0.5 seconds after returning its result.")
    args = parser.parse_args()
    args.binary = args.binary.resolve()
    kinds = args.kind or ["commands", "browser"]
    if "browser" in kinds and (args.desktop_template is None or args.browser_pack is None):
        parser.error("Browser checks require --desktop-template and --browser-pack.")
    results = []
    for kind in kinds:
        results.append(check(args, kind))
        if args.results:
            args.results.write_text(json.dumps(results, indent=2) + "\n")
