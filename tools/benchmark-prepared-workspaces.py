"""Compare ordinary and opt-in prepared command launches in alternating isolated trials."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
from pathlib import Path
import runpy
import statistics
import subprocess
import tempfile
import time

profile = runpy.run_path(str(Path(__file__).with_name('profile-workspace-startup.py')))


def summarize(rows, skip_first=True):
    values=sorted(row['useful_seconds'] for row in (rows[1:] if skip_first else rows) if row['completed'])
    result={'attempted':len(rows),'failed':sum(not row['completed'] for row in rows),
            'subsequent_completed':len(values)}
    if rows and skip_first:
        result['first_seconds']=rows[0].get('useful_seconds')
    if values:
        result.update(p50=statistics.median(values),p95=values[math.ceil(.95*len(values))-1])
    return result


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for flag in ('binary','template','output'):
        parser.add_argument('--'+flag,type=Path,required=True)
    parser.add_argument('--rounds',type=int,default=20)
    parser.add_argument('--pairs',type=int,default=20)
    args=parser.parse_args()
    if args.rounds<1 or args.pairs<0:parser.error('rounds must be positive and pairs nonnegative')
    if args.output.exists():parser.error('choose a new output file')
    args.output.parent.mkdir(parents=True,exist_ok=True)
    report={'status':'running','requested_subsequent_per_path':args.rounds,'requested_pairs_per_path':args.pairs,
            'endpoint':'Acquire invocation through verified output reading the approved 256 KiB baseline.',
            'cache':'Two fresh libraries. First launches include raw-disk preparation and, for prepared mode, building and validating its OS cache. No VM is prewarmed.',
            'excluded':'Image download and model inference.',
            'samples':{'existing':[],'prepared':[]},'pairs':{'existing':[],'prepared':[]},'cleanup':{},'errors':[],
            'cpus_per_vm':2,'gib_per_vm':2,
            'machine':subprocess.check_output(['sysctl','-n','machdep.cpu.brand_string'],text=True).strip(),
            'memory_bytes':int(subprocess.check_output(['sysctl','-n','hw.memsize'],text=True)),
            'macos':subprocess.check_output(['sw_vers','-productVersion'],text=True).strip()}
    for name,path in (('binary',args.binary),('template',args.template)):
        with path.open('rb') as stream:report[name+'_sha256']=hashlib.file_digest(stream,'sha256').hexdigest()
    def save():
        tmp=args.output.with_suffix('.tmp');tmp.write_text(json.dumps(report,indent=2)+'\n');tmp.replace(args.output)
    save()
    libs={}
    try:
        for kind in ('existing','prepared'):
            lib=profile['Library'](args,Path(tempfile.mkdtemp(prefix='dvm-'+kind+'-')))
            libs[kind]=lib
            lib.env['DESKVM_PREPARED_OS']='1' if kind=='prepared' else '0'
            lib.env['DESKVM_STARTUP_TRACE']='1'
            lib.start()
            lib.key=profile['project'](lib)
        for index in range(args.rounds+1):
            for kind in (('existing','prepared') if index%2==0 else ('prepared','existing')):
                lib=libs[kind]
                row=profile['measure'](lib,lib.key,False,index)
                report['samples'][kind].append(row)
                report[kind+'_summary']=summarize(report['samples'][kind])
                save()
                print(kind,index,row.get('useful_seconds'),row.get('error',''),flush=True)
                profile['cleanup'](lib)
                if not row['completed']:raise RuntimeError('A launch failed; inspect the recorded trial')
        for index in range(args.pairs):
            for kind in (('existing','prepared') if index%2==0 else ('prepared','existing')):
                lib=libs[kind]
                row={'round':index,'completed':False}
                try:
                    def launch(member):
                        started=time.monotonic()
                        result=profile['command'](lib,lib.key,1000000+index*2+member)
                        return started,started+result['useful_seconds']
                    with ThreadPoolExecutor(max_workers=2) as pool:
                        a,b=list(pool.map(launch,(0,1)))
                    row['useful_seconds']=max(a[1],b[1])-min(a[0],b[0])
                    ready=[s for s in lib.rpc(None,'activity') if s['phase']=='ready']
                    if len(ready)!=2:raise RuntimeError('Both copies were not retained until useful work completed')
                    identities={(lib.root/'.workspaces'/s['session']/'machine-id').read_bytes() for s in ready}
                    if len(identities)!=2:raise RuntimeError('The two copies share a VZ identity')
                    row['completed']=True
                except Exception as error:
                    row['error']=str(error)[:600]
                report['pairs'][kind].append(row)
                report[kind+'_pair_summary']=summarize(report['pairs'][kind],False)
                save()
                print(kind,'pair',index,row.get('useful_seconds'),row.get('error',''),flush=True)
                profile['cleanup'](lib)
                if not row['completed']:raise RuntimeError('A paired launch failed; inspect the recorded trial')
    except Exception as error:
        report['errors'].append(str(error)[:600])
    finally:
        for kind,lib in libs.items():
            result=profile['retire'](lib);report['cleanup'][kind]=result
            if not result['retired'] or result['errors']:report['errors'].append(kind+' cleanup failed')
        failed=bool(report['errors']) or any(len(rows)!=args.rounds+1 or any(not row['completed'] for row in rows)
                                           for rows in report['samples'].values())
        failed=failed or any(len(rows)!=args.pairs or any(not row['completed'] for row in rows)
                             for rows in report['pairs'].values())
        report['status']='failed' if failed else 'completed'
        save()
    return failed


if __name__=='__main__':
    raise SystemExit(main())
