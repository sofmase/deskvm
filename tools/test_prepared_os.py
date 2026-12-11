"""Exercise the opt-in prepared OS cache with real isolated workspaces and faults."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import signal
import subprocess
import tempfile
import time

profile = runpy.run_path(str(Path(__file__).with_name('profile-workspace-startup.py')))
Library, until = profile['Library'], profile['until']


class Fixture:
    def __init__(self, args):
        self.args, self.sequence = args, 0
        self.lib = Library(args, Path(tempfile.mkdtemp(prefix='dvm-prepared-test-')))
        self.root = self.lib.root
        self.lib.env['DESKVM_PREPARED_OS'] = '1'
        helpers = self.root / 'helpers'
        helpers.mkdir()
        wrapper = helpers / 'hdiutil'
        wrapper.write_text('''#!/usr/bin/env python3
import json,os,pathlib,sys
seed=pathlib.Path(sys.argv[-1]); config=seed/'launch.json'
mode=pathlib.Path(os.environ['DESKVM_FIXTURE_MODE']).read_text().strip()
if config.exists() and mode!='normal':
 data=json.loads(config.read_text())
 if mode=='duplicate':
  config.write_text(json.dumps(data).replace('"schema": 1','"schema": 1, "schema": 1'))
 elif mode=='wrong-baseline':
  data['baseline']='0'*64; config.write_text(json.dumps(data))
 else: raise ValueError(mode)
os.execv('/usr/bin/hdiutil',['/usr/bin/hdiutil',*sys.argv[1:]])
''')
        wrapper.chmod(0o700)
        self.mode = self.root / 'mode'
        self.mode.write_text('normal')
        self.lib.env['DESKVM_FIXTURE_MODE'] = str(self.mode)
        self.lib.env['PATH'] = str(helpers) + ':' + self.lib.env['PATH']

    def ident(self):
        self.sequence += 1
        return f'prepared-{self.sequence}'

    def acquire(self, key=None, ttl=300):
        return self.lib.rpc(key or self.key, 'acquire', project='fixture', conversation='prepared-test',
                            request_id=self.ident(), profile='offline', ttl_seconds=ttl)

    def state(self, state, key=None):
        return self.lib.rpc(key or self.key, 'reconnect', session=state['session'], run=state['run'])['workspace']

    def ready(self, state, key=None):
        state = until(lambda:self.state(state,key), lambda s:s['phase'] in ('ready','lost','ended','expired'), seconds=150)
        assert state['phase'] == 'ready', state
        return state

    def execute(self, state, argv, key=None):
        return self.lib.rpc(key or self.key, 'exec', session=state['session'], run=state['run'],
                            version=state['version'], operation=self.ident(), argv=argv, timeout=15)

    def identity(self, state):
        result = self.execute(state, ['python3','-c',
            "import json,os,pathlib; print(json.dumps({'boot':pathlib.Path('/proc/sys/kernel/random/boot_id').read_text().strip(),'machine':pathlib.Path('/etc/machine-id').read_text().strip(),'random':os.getrandom(32).hex(),'prepared':pathlib.Path('/run/deskvm-prepare-ready').exists(),'file':len(pathlib.Path('file-31').read_bytes())}))"])
        assert result['exit_code'] == 0, result
        value = json.loads(result['stdout'])
        assert value['prepared'] and value['file'] == 4096, value
        return value

    def end(self, state, key=None):
        state = self.state(state,key)
        return self.lib.rpc(None,'end',session=state['session'],version=state['version'])

    def worker(self, state):
        expected = f'{self.lib.binary} workspace worker {state["session"]}'
        rows = subprocess.check_output(['ps','-axo','pid=,command='],text=True)
        return next(int(line.split(None,1)[0]) for line in rows.splitlines()
                    if line.split(None,1)[1] == expected)

    def current(self):
        return [p for p in (self.root/'.cache/prepared-command-v1').iterdir() if p.is_dir() and len(p.name)==64]


def check_interruption(fx, after_receipt):
    first=fx.acquire()
    cache=fx.root/'.cache/prepared-command-v1'
    def observed():
        files=list(cache.glob('build-*/seal.log'))
        return bool(files and (not after_receipt or 'DESKVM-PREPARED ' in files[0].read_text(errors='replace')))
    until(observed,bool,seconds=45)
    pid=fx.worker(first)
    os.kill(pid,signal.SIGSTOP)
    until(lambda:subprocess.check_output(['ps','-o','stat=','-p',str(pid)],text=True),
          lambda state:'T' in state,seconds=5)
    logs=list(cache.glob('build-*/seal.log'))
    assert len(logs)==1
    assert ('DESKVM-PREPARED ' in logs[0].read_text(errors='replace')) == after_receipt
    second=fx.acquire()
    assert not fx.current(), 'Builder published before the controlled interruption'
    fx.end(first)
    second=fx.ready(second)
    assert fx.identity(second)['prepared']
    assert len(fx.current())==1 and not list(cache.glob('build-*'))
    fx.end(second)
    return ('post-receipt' if after_receipt else 'pre-receipt')+' interrupted builder; stopped PID and receipt boundary confirmed; concurrent waiter rebuilt safely'


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for flag in ('binary','template','output'):
        parser.add_argument('--'+flag,type=Path,required=True)
    args=parser.parse_args()
    if args.output.exists():parser.error('choose a new output file')
    args.output.parent.mkdir(parents=True,exist_ok=True)
    report={'status':'running','checks':[],'cleanup':[],
            'binary_sha256':hashlib.sha256(args.binary.read_bytes()).hexdigest()}
    fixtures=[]
    def save():args.output.write_text(json.dumps(report,indent=2)+'\n')
    def passed(name):
        report['checks'].append(name);save();print('PASS:',name,flush=True)
    def make():
        fx=Fixture(args);fixtures.append(fx)
        fx.lib.start();fx.key=profile['project'](fx.lib)
        return fx
    try:
        fx=make()
        a,b=fx.acquire(),fx.acquire()
        with ThreadPoolExecutor(max_workers=2) as pool:
            a,b=list(pool.map(fx.ready,(a,b)))
        ia,ib=fx.identity(a),fx.identity(b)
        assert all(ia[key]!=ib[key] for key in ('boot','machine','random'))
        assert (fx.root/'.workspaces'/a['session']/'machine-id').read_bytes() != (fx.root/'.workspaces'/b['session']/'machine-id').read_bytes()
        assert len(fx.current())==1 and not list((fx.root/'.cache/prepared-command-v1').glob('build-*'))
        for state,label in ((a,'A'),(b,'B')):
            value=fx.execute(state,['sh','-c',f'test ! -e independent && echo {label} > independent; cat independent'])
            assert value['exit_code']==0 and value['stdout'].strip()==label,value
        passed('concurrent first build, independent Linux/VZ identities and writes, approved baseline')

        # Preserve a separate read-only snapshot for stopped-filesystem inspection.
        inspected=args.output.with_suffix('.cache')
        inspected.mkdir(mode=0o700)
        cached=fx.current()[0]
        subprocess.run(['cp','-c',cached/'disk',inspected/'disk'],check=True)
        shutil.copy2(cached/'receipt.json',inspected/'receipt.json')
        report['inspection_snapshot']=str(inspected.resolve());save()

        fx.end(b)
        disk=cached/'disk';disk.chmod(0o600)
        with disk.open('r+b') as stream:
            stream.seek(8192);value=stream.read(1);stream.seek(8192);stream.write(bytes([value[0]^1]));stream.flush();os.fsync(stream.fileno())
        corrupt=fx.acquire()
        corrupt=until(lambda:fx.state(corrupt),lambda s:s['phase'] not in ('queued','preparing'),seconds=60)
        assert corrupt['phase']=='lost' and 'checksum changed' in corrupt['detail'],corrupt
        assert not (fx.root/'.workspaces'/corrupt['session']/'machine-id').exists()
        fx.end(corrupt)
        assert fx.identity(a)['boot']==ia['boot']
        passed('same-size cache corruption rejected; existing clone preserved')

        parked=fx.lib.rpc(fx.key,'lifecycle',session=a['session'],run=a['run'],version=a['version'],
                          operation='park',request_id=fx.ident())['workspace']
        parked=until(lambda:fx.state(parked),lambda s:s['phase']=='parked',seconds=60)
        with (fx.root/'.cache/prepared-command-v1/lock').open('rb') as lock:
            fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
            shutil.rmtree(cached)
        resumed=fx.lib.rpc(fx.key,'lifecycle',session=parked['session'],run=parked['run'],version=parked['version'],
                           operation='resume',request_id=fx.ident())['workspace']
        resumed=fx.ready(resumed)
        assert fx.identity(resumed)['boot']==ia['boot']
        assert fx.execute(resumed,['cat','independent'])['stdout'].strip()=='A'
        assert not fx.current(), 'Resume unexpectedly rebuilt or depended on the global cache'
        fx.end(resumed)
        passed('Park/Resume retains boot, tmpfs readiness and files after global cache deletion')

        policy=fx.root/'readonly.json';policy.write_text(json.dumps({'read_only':True}))
        key=fx.root/'readonly.key'
        fx.lib.cli('workspace','pair','Read only','fixture',key,a['baseline'],policy).check_returncode()
        readonly=fx.ready(fx.acquire(key),key)
        assert fx.execute(readonly,['sh','-c','echo forbidden > file-31'],key)['exit_code']!=0
        assert fx.execute(readonly,['sh','-c','wc -c < file-31'],key)['stdout'].strip()=='4096'
        fx.end(readonly,key)
        passed('read-only policy enforced on a fresh prepared clone')

        for mode in ('duplicate','wrong-baseline'):
            fx.mode.write_text(mode)
            failed=fx.acquire()
            failed=until(lambda:fx.state(failed),lambda s:s['phase'] not in ('queued','preparing'),seconds=140)
            assert failed['phase']=='lost',failed
            assert fx.lib.rpc(fx.key,'exec',session=failed['session'],run=failed['run'],version=failed['version'],
                              operation=fx.ident(),argv=['true'],timeout=5,denied=True)
            fx.end(failed)
            passed(mode+' seed fails closed without exposing a usable command workspace')
        fx.mode.write_text('normal')

        for after_receipt in (False,True):
            interrupted=make()
            passed(check_interruption(interrupted,after_receipt))

        expiring=make()
        request=expiring.acquire(ttl=10)
        cache=expiring.root/'.cache/prepared-command-v1'
        until(lambda:bool(list(cache.glob('build-*/seal.log'))),bool,seconds=30)
        os.kill(expiring.worker(request),signal.SIGSTOP)
        expired=until(lambda:expiring.state(request),lambda s:s['phase']=='expired',seconds=30)
        until(lambda:expiring.lib.rpc(None,'capacity',limits=None),lambda c:c['used_vms']==0,seconds=30)
        assert not expiring.current()
        assert expiring.lib.rpc(expiring.key,'exec',session=expired['session'],run=expired['run'],
                                version=expired['version'],operation=expiring.ident(),argv=['true'],timeout=5,denied=True)
        passed('expiry during a stopped builder prevents publication and releases capacity')

        report['status']='completed'
    except Exception as error:
        report.update(status='failed',error=str(error));save();raise
    finally:
        for fx in fixtures:
            result=profile['retire'](fx.lib);report['cleanup'].append(result)
            if not result['retired'] or result['errors']:report['status']='failed'
        save()
    return report['status']!='completed'


if __name__=='__main__':
    raise SystemExit(main())
