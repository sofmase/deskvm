"""Measure accepted local requests through first useful guest output in fresh test roots."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import math
from pathlib import Path
import runpy
import statistics
import subprocess
import tempfile
import time
import uuid

fixture = runpy.run_path(str(Path(__file__).with_name("test-workspaces.py")))
Library = fixture["Library"]
until = fixture["until"]


def host(*argv):
    return subprocess.check_output(argv,text=True).strip()


def summary(samples):
    ordered=sorted(samples)
    return dict(n=len(ordered),p50=round(statistics.median(ordered),3),
                p95=round(ordered[math.ceil(.95*len(ordered))-1],3),max=round(ordered[-1],3))


def measure(lib, baseline, pair_count, solo_count):
    key=lib.root/"bench.key"
    lib.cli("workspace","pair","Benchmark","fixture",key,baseline).check_returncode()
    failures=[]

    def trial():
        tag=uuid.uuid4().hex
        start=time.monotonic()
        s=lib.rpc(key,"acquire",request_id=tag,conversation=tag,project="fixture",profile="offline",ttl_seconds=100)
        ids={k:s[k] for k in ("session","run")}
        try:
            s=until(lambda:lib.rpc(key,"reconnect",**ids)["workspace"],lambda v:v["phase"] not in ("queued", "preparing"),seconds=90)
            if s["phase"]!="ready":
                raise RuntimeError(s["detail"])
            result=lib.rpc(key,"exec",**ids,version=s["version"],operation="first",
                           argv=["sh","-c","test -s file-31 && wc -c < file-31"],timeout=10)
            if result["exit_code"] or result["stdout"].strip()!="4096":
                raise RuntimeError(result)
            elapsed=time.monotonic()-start
            return start, start+elapsed
        finally:
            final=lib.rpc(key,"reconnect",**ids)["workspace"]
            lib.rpc(None,"end",session=s["session"],version=final["version"])

    cold=trial()
    solo=[]
    for _ in range(solo_count):
        try:
            a,b=trial()
            solo.append(b-a)
        except Exception as e:
            failures.append(str(e))
    pairs=[]
    with ThreadPoolExecutor(max_workers=2) as pool:
        for _ in range(pair_count):
            tasks=[pool.submit(trial) for _ in range(2)]
            try:
                a,b=[f.result() for f in tasks]
                pairs.append(max(a[1],b[1])-min(a[0],b[0]))
            except Exception as e:
                failures.append(str(e))
    return dict(first_without_raw_cache=round(cold[1]-cold[0],3),single=summary(solo),both_ready=summary(pairs),
                single_samples=[round(v,3) for v in solo],pair_samples=[round(v,3) for v in pairs],
                attempted_rounds=1+solo_count+pair_count,failed_rounds=len(failures),errors=failures)

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,required=True)
    parser.add_argument("--template",type=Path,required=True)
    parser.add_argument("--single",type=int,default=20)
    parser.add_argument("--pairs",type=int,default=20)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dvm-speed-") as d:
        lib=Library(args,Path(d))
        try:
            repo=lib.root/"fixture"
            repo.mkdir()
            for i in range(64):
                (repo/f"file-{i}").write_bytes(bytes([i])*4096)
            for cmd in [["init","-q"],["add","."],["-c","user.name=Benchmark","-c","user.email=bench@example.invalid","-c","commit.gpgsign=false","commit","-qm","Fixture"]]:
                subprocess.run(["git","-C",repo,*cmd],check=True)
            lib.start()
            def project(*args):
                p=lib.cli("project",*args)
                p.check_returncode()
                return json.loads(p.stdout)
            preview=project("preview",repo,"HEAD")
            project("save",repo,"HEAD",preview["baseline"])
            result=measure(lib,preview["baseline"],args.pairs,args.single)
            result.update(model=host("sysctl","-n","machdep.cpu.brand_string"),memory_bytes=int(host("sysctl","-n","hw.memsize")),
                          macos=host("sw_vers","-productVersion"),guest_cpu=2,guest_gib=2,
                          files=len(preview["files"]),project_bytes=preview["bytes"],qcow2_bytes=args.template.stat().st_size)
            print(json.dumps(result,indent=2))
        finally:
            lib.stop()
            lib.log.close()
