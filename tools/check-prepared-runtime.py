"""Inspect SSH exclusion after boot/reload using a root observer in a fixture-only seed.

The observer adds no privileges to the command runner. Performance tests use normal
seeds without this observer, which starts only in this disposable test library.
"""
import argparse
import hashlib
import json
from pathlib import Path
import runpy
import tempfile

profile = runpy.run_path(str(Path(__file__).with_name('profile-workspace-startup.py')))
GUEST = r'''
import json, os, subprocess, time
from pathlib import Path
report={'checks':[]}
try:
    assert os.getuid()==0
    # Let the ordinary boot transaction finish, not just the prepare service.
    for _ in range(100):
        done=subprocess.check_output(['systemctl','show','--property=FinishTimestampMonotonic','--value'],text=True)
        if int(done.strip())>0:break
        time.sleep(.1)
    else:raise RuntimeError('Boot transaction did not finish')
    assert os.readlink('/etc/systemd/system-generators/systemd-ssh-generator')=='/dev/null'
    for stage in ('boot','reload'):
        if stage=='reload':subprocess.run(['systemctl','daemon-reload'],check=True)
        sockets=subprocess.check_output(['systemctl','list-sockets','--all','--no-pager','--no-legend','--plain'],text=True)
        assert 'deskvm-run.socket' in sockets,sockets
        assert 'ssh' not in sockets.lower(),sockets
        for directory in Path('/run/systemd').glob('generator*'):
            assert not list(directory.rglob('sshd*.socket')),str(directory)
        for unit in ('sshd-vsock.socket','sshd-unix-local.socket','ssh.socket'):
            state=subprocess.check_output(['systemctl','show','--property=ActiveState','--value',unit],text=True).strip()
            assert state=='inactive',(unit,state)
        report['checks'].append(stage+': managed command socket active; no SSH listener or generated SSH socket')
    report['status']='passed'
except Exception as error:
    report.update(status='failed',error=str(error))
temporary=Path('/run/deskvm-runtime-report.tmp')
temporary.write_text(json.dumps(report))
temporary.replace('/run/deskvm-runtime-report.json')
'''


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('binary','template','output'):
        parser.add_argument('--'+name,type=Path,required=True)
    args=parser.parse_args()
    if args.output.exists():parser.error('choose a new output file')
    args.output.parent.mkdir(parents=True,exist_ok=True)
    lib=profile['Library'](args,Path(tempfile.mkdtemp(prefix='dvm-runtime-check-')))
    helpers=lib.root/'helpers';helpers.mkdir()
    wrapper=helpers/'hdiutil'
    injection="subprocess.Popen(['/usr/bin/python3','-I','-c',"+repr(GUEST)+"])"
    wrapper.write_text('''#!/usr/bin/env python3
import os,pathlib,sys
p=pathlib.Path(sys.argv[-1])/'user-data'
if p.exists():
 lines=p.read_text().splitlines()
 found=[i for i,line in enumerate(lines) if line.strip()=="Path('/run/deskvm-prepare-ready').touch(mode=0o444)"]
 assert len(found)==1,found
 index=found[0];line=lines[index];indent=line[:len(line)-len(line.lstrip())]
 lines.insert(index,indent+'''+repr(injection)+''')
 p.write_text('\\n'.join(lines)+'\\n')
os.execv('/usr/bin/hdiutil',['/usr/bin/hdiutil',*sys.argv[1:]])
''')
    wrapper.chmod(0o700)
    lib.env.update(DESKVM_PREPARED_OS='1',PATH=str(helpers)+':'+lib.env['PATH'])
    report={'status':'running','fixture_root_observer':True,
            'binary_sha256':hashlib.sha256(args.binary.read_bytes()).hexdigest()}
    try:
        lib.start();key=profile['project'](lib)
        initial=lib.rpc(key,'acquire',project='fixture',conversation='runtime-check',request_id='create',profile='offline',ttl_seconds=180)
        scope={k:initial[k] for k in ('session','run')}
        state=profile['until'](lambda:lib.rpc(key,'reconnect',**scope)['workspace'],
                              lambda s:s['phase'] not in ('queued','preparing'),seconds=100)
        assert state['phase']=='ready',state
        result=lib.rpc(key,'exec',**scope,version=state['version'],operation='read-runtime',
                       argv=['sh','-c','for i in 1 2 3 4 5 6 7 8 9 10 11 12; do test -s /run/deskvm-runtime-report.json && exec cat /run/deskvm-runtime-report.json; sleep 1; done; exit 1'],timeout=20)
        assert result['exit_code']==0,result
        report['guest']=json.loads(result['stdout'])
        assert report['guest']['status']=='passed',report['guest']
        for index in range(5):
            result=lib.rpc(key,'exec',**scope,version=state['version'],operation='repeat-'+str(index),
                           argv=['sh','-c','test -s file-31 && id -u'],timeout=10)
            assert result['exit_code']==0 and result['stdout'].strip()=='1000',result
        report['repeated_restricted_commands']=5
        report['status']='passed'
    except Exception as error:
        report.update(status='failed',error=str(error))
    finally:
        report['cleanup']=profile['retire'](lib)
        if not report['cleanup']['retired'] or report['cleanup']['errors']:report['status']='failed'
        args.output.write_text(json.dumps(report,indent=2)+'\n')
    print(json.dumps(report,indent=2),flush=True)
    return report['status']!='passed'


if __name__=='__main__':
    raise SystemExit(main())
