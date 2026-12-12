"""Time a real Firefox click in one workspace and a pair from the same approved Git baseline."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import hashlib
import json
import math
from pathlib import Path
import runpy
import statistics
import subprocess
import tempfile
import time
import uuid

from check_workspace_browser import prepare_browser_project
from workspace_browser_fixture import button_visible

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library, until = fixture["Library"], fixture["until"]


@dataclass(frozen=True)
class Launch:
    started: float
    clicked: float
    ready: float
    painted: float
    page: str


def click(lib, key):
    tag = uuid.uuid4().hex
    started = time.monotonic()
    s = lib.rpc(key, "acquire", request_id=tag, conversation="benchmark", project="web",
                profile="offline", ttl_seconds=150)
    ids = {k:s[k] for k in ("session", "run")}
    state = until(lambda:lib.rpc(key,"reconnect",**ids)["workspace"],
                  lambda w:w["phase"] not in ("queued", "preparing"),seconds=100)
    if state["phase"]!="ready":
        raise RuntimeError(state["detail"])
    ready = time.monotonic()
    version = state["version"]
    def observe(image):
        return lib.rpc(key,"window_observe",**ids,version=version,image=image)
    deadline = time.monotonic() + 20
    while True:
        painted = observe(True)
        if "|0|" in painted["title"] and button_visible(painted["png"], painted["width"], painted["height"]):
            break
        if time.monotonic() >= deadline:
            # Only this synthetic benchmark saves a failure image, in its own results directory.
            evidence = lib.args.output.parent / (lib.args.output.stem + "-frames")
            evidence.mkdir(exist_ok=True)
            image = evidence / (tag + ".png")
            image.write_bytes(base64.b64decode(painted["png"], validate=True))
            raise RuntimeError(f"Page did not paint; title={painted['title']!r}, window={painted['window']}, frame={image.name}")
        time.sleep(.1)
    token = painted["title"].split("|")[0]
    first_frame = time.monotonic()
    receipt = lib.rpc(key,"window_input",**ids,version=version,operation="first-click",
                      window=painted["window"],event={"type":"click","x":170,"y":200})
    if receipt["status"] != "delivered":
        raise RuntimeError("Input was not delivered")
    until(lambda:observe(False),lambda w:token+"|1|" in w["title"] and w["window"]==painted["window"],seconds=12)
    return Launch(started, time.monotonic(), ready, first_frame, token)


def group(lib, key, count):
    # Keep both guests alive until both pages respond.
    try:
        with ThreadPoolExecutor(max_workers=count) as pool:
            rows = list(pool.map(lambda _: click(lib, key), range(count)))
        if len({row.page for row in rows}) != count:
            raise AssertionError("Two guests returned the same page identity")
        start = min(row.started for row in rows)
        return {
            "confirmed_click": round(max(row.clicked for row in rows) - start, 3),
            "broker_ready": round(max(row.ready for row in rows) - start, 3),
            "painted_button": round(max(row.painted for row in rows) - start, 3),
        }
    finally:
        for session in lib.rpc(None, "activity"):
            if session["phase"] in ("queued", "preparing", "ready", "lost"):
                lib.rpc(None, "end", session=session["session"], version=session["version"])


def summarize(values):
    elapsed = sorted(row["confirmed_click"] for row in values if "confirmed_click" in row)
    summary = {"attempted": len(values), "completed": len(elapsed)}
    if elapsed:
        summary.update(p50=round(statistics.median(elapsed), 3),
                       p95=elapsed[math.ceil(.95 * len(elapsed)) - 1])
    return summary


def measure(lib, key, count):
    try:
        return group(lib, key, count)
    except Exception as error:
        return {"error": str(error)[:600]}


def system(*args):
    return subprocess.check_output(args, text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "template", "desktop-template", "browser-pack", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=20)
    parser.add_argument("--light", action="store_true", help="Use prepared Firefox on demand")
    parser.add_argument("--memory-gib", type=int, choices=(1, 2, 3, 4), default=2)
    args = parser.parse_args()
    if args.memory_gib == 1 and not args.light:
        parser.error("1 GiB requires --light")
    if args.rounds < 1:
        parser.error("rounds must be positive")
    if args.output.exists():
        parser.error("choose a new output file")

    report = {
        "endpoint": "From invoking acquire until the first click changes the visible Firefox "
                    "page. Both members of a pair remain live until both respond.",
        "machine": system("sysctl", "-n", "machdep.cpu.brand_string"),
        "memory_bytes": int(system("sysctl", "-n", "hw.memsize")),
        "macos": system("sw_vers", "-productVersion"),
        "vcpu_per_vm": 2,
        "gib_per_vm": args.memory_gib,
        "lightweight": args.light,
        "fixture": "One committed index.html. Each VM uses a fresh copy of the approved "
                   "project. The test checks the button pixel before clicking.",
        "single": [],
        "pair": [],
        "requested_rounds_per_configuration": args.rounds,
    }
    for label, path in (("executable", args.binary), ("runtime_pack", args.browser_pack)):
        with path.open("rb") as stream:
            report[label + "_sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()

    def save():
        tmp = args.output.with_suffix(".tmp")
        tmp.write_text(json.dumps(report, indent=2) + "\n")
        tmp.replace(args.output)

    with tempfile.TemporaryDirectory(prefix="dvm-fx-") as directory:
        lib = Library(args, Path(directory))
        try:
            lib.start()
            key, installation = prepare_browser_project(lib, lightweight=args.light, memory_gib=args.memory_gib)
            report["install_seconds"] = round(installation, 3)
            report["project_bytes"] = (lib.root / "web-project/index.html").stat().st_size
            report["first_without_raw_disk_cache"] = measure(lib, key, 1)
            save()
            for round_index in range(args.rounds):
                sequence = [("single", 1), ("pair", 2)]
                if round_index % 2:
                    sequence.reverse()
                for name, count in sequence:
                    row = measure(lib, key, count)
                    report[name].append(row)
                    print(f"{name} {round_index + 1}: {row}", flush=True)
                    save()
        finally:
            lib.stop()
            lib.log.close()

    report["summary"] = {name: summarize(report[name]) for name in ("single", "pair")}
    save()
    if "error" in report["first_without_raw_disk_cache"] or any(
        "error" in row for name in ("single", "pair") for row in report[name]
    ):
        raise SystemExit("One or more graphical launches failed. See the result file.")


if __name__ == "__main__":
    main()
