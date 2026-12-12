"""Real interrupted-workspace recovery in an isolated library; never owner VMs."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import runpy
import signal
import sqlite3
import struct
import subprocess
import tempfile
import time
import uuid

profile = runpy.run_path(str(Path(__file__).with_name('profile-workspace-startup.py')))
Library, until = profile['Library'], profile['until']


def install_boot_marker(lib):
    helpers = lib.root / 'helpers'; helpers.mkdir()
    wrapper = helpers / 'hdiutil'
    marker = "from pathlib import Path\nimport os\np=Path('/workspace/recovery-boot-count')\np.write_text(str(int(p.read_text())+1) if p.exists() else '1')\nos.chown(p,1000,1000)\n"
    wrapper.write_text(r'''#!/usr/bin/env python3
import os,pathlib,sys
p=pathlib.Path(sys.argv[-1])/'user-data'
if p.exists() and p.parent.name=='seed' and 'file-recovery' not in p.parts:
 data=p.read_text();assert data.count('runcmd:\n')==1
 files=''
 for path,content in [('/usr/local/lib/recovery-boot-marker.py', ''' + repr(marker) + r'''),('/etc/systemd/system/recovery-boot-marker.service','[Unit]\nAfter=local-fs.target\n[Service]\nType=oneshot\nExecStart=/usr/bin/python3 -I /usr/local/lib/recovery-boot-marker.py\n[Install]\nWantedBy=multi-user.target\n')]:
  files+='  - path: '+path+"\n    permissions: '0644'\n    content: |\n"+''.join('      '+line+'\n' for line in content.splitlines())
 data=data.replace('runcmd:\n',files+'runcmd:\n')
 data+='  - [systemctl, daemon-reload]\n  - [systemctl, enable, --now, recovery-boot-marker.service]\n'
 p.write_text(data)
if p.exists() and 'file-recovery' in p.parts:
 root=next(parent for parent in p.parents if parent.name.startswith('dvm-recover-'))
 if (root/'interrupt-mount').exists():
  data=p.read_text()
  step="project = mount / 'workspace'"
  if step in data:
   assert data.count(step)==1
   # Fail only after the real source mount and its flag checks, before bind.
   p.write_text(data.replace(step,"raise InterruptedError('QA interrupted after verified source mount')"))
 if (root/'hold-recovery').exists():
  import json,subprocess
  marker=root/'recovery-helper.tmp'
  marker.write_text(json.dumps({'pid':os.getpid(),'group':os.getpgrp()}))
  marker.replace(root/'recovery-helper.json')
  subprocess.run(['/bin/sleep','120'],check=True)
os.execv('/usr/bin/hdiutil',['/usr/bin/hdiutil',*sys.argv[1:]])
''')
    compile(wrapper.read_text(),str(wrapper),'exec')
    wrapper.chmod(0o700)
    lib.env.update(PATH=str(helpers)+':'+lib.env['PATH'],DESKVM_PREPARED_OS='0')


def sha(path):
    with path.open('rb') as source:
        return hashlib.file_digest(source,'sha256').hexdigest()


def retired(lib, session):
    with (lib.root / '.workspaces/worker-locks' / (session+'.lock')).open('rb') as lock:
        try:
            fcntl.flock(lock,fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except BlockingIOError:
            return False


def worker_pid(lib, session):
    rows=subprocess.run(['/bin/ps','-axo','pid=,command='],text=True,capture_output=True,check=True).stdout.splitlines()
    suffix=f'{lib.binary} workspace worker {session}'
    pids=[int(line.strip().split(None,1)[0]) for line in rows if line.strip().split(None,1)[-1]==suffix]
    assert len(pids)==1,pids
    return pids[0]


def fat_disk(source, target):
    """Present the pinned Debian disk's FAT EFI volume as partition 1 of a scratch image."""
    with source.open('rb') as image:
        image.seek(512)
        header = image.read(512)
        assert header[:8] == b'EFI PART'
        start, count, size = struct.unpack_from('<QII', header, 72)
        assert 0 < count <= 1024 and 128 <= size <= 4096
        image.seek(start * 512)
        efi = uuid.UUID('c12a7328-f81f-11d2-ba4b-00a0c93ec93b').bytes_le
        entries = [image.read(size) for _ in range(count)]
        partition, = [entry for entry in entries if entry[:16] == efi]
        first, last = struct.unpack_from('<QQ', partition, 32)
        sectors = last - first + 1
        assert 0 < sectors <= 524288
        image.seek(first * 512)
        volume = image.read(sectors * 512)
        assert len(volume) == sectors * 512 and volume[510:512] == b'\x55\xaa'
        assert b'FAT' in (volume[54:62] + volume[82:90])
    mbr = bytearray(512)
    mbr[450] = 0x0c if b'FAT32' in volume[82:90] else 0x0e
    struct.pack_into('<II', mbr, 454, 2048, sectors)
    mbr[510:] = b'\x55\xaa'
    with target.open('xb') as image:
        image.write(mbr)
        image.seek(2048 * 512)
        image.write(volume)


def storage_faults(lib, state, disk, before):
    session = state['session']
    store = lib.root / '.workspaces'
    scratch = store / 'runtime' / session / 'file-recovery'
    database = store / 'workspaces.sqlite'

    def check_cleanup():
        until(lambda: retired(lib, session), bool)
        until(lambda: lib.rpc(None, 'capacity')['used_vms'], lambda n: n == 0)
        until(lambda: list(scratch.glob('*')), lambda paths: not paths)
        with sqlite3.connect(database) as db:
            assert not db.execute('SELECT 1 FROM captured_reviews WHERE session=?', (session,)).fetchall()
            assert not db.execute("SELECT 1 FROM workspace_storage WHERE session=? AND kind='file_recovery'",
                                  (session,)).fetchall()

    def reject():
        result = lib.rpc(None, 'recover_review', session=session, version=state['version'], denied=True)
        check_cleanup()
        return result

    # Reproduce the two possible on-disk outcomes at the atomic clone boundary
    # with the broker stopped. No test switch or artificial delay in the product.
    lib.stop(crash=True)
    clonefile = ctypes.CDLL(None, use_errno=True).clonefile
    clonefile.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32]
    clonefile.restype = ctypes.c_int
    for cloned in (False, True):
        key = uuid.uuid4().hex
        with sqlite3.connect(database) as db:
            db.execute("INSERT INTO workspace_storage(session,kind,key,bytes) VALUES(?,'file_recovery',?,?)",
                       (session, key, disk.stat().st_size + (7 << 30)))
        folder = scratch / key
        folder.mkdir(mode=0o700, parents=True)
        if cloned:
            result = clonefile(os.fsencode(disk), os.fsencode(folder / 'source-disk'), 1)
            assert result == 0, os.strerror(ctypes.get_errno())
            assert (folder / 'source-disk').stat().st_size == disk.stat().st_size
    lib.start()
    check_cleanup()
    assert sha(disk) == before

    # Force a genuine APFS clone error without altering any original content.
    mode = disk.stat().st_mode & 0o777
    try:
        disk.chmod(0)
        failure = reject()
        assert 'private copy-on-write recovery disk' in failure, failure
    finally:
        disk.chmod(mode)
    assert sha(disk) == before

    volume = lib.root / 'unsupported'
    original = lib.root / 'original'
    fat_disk(disk, volume)
    checksum = sha(volume)
    disk.rename(original)
    try:
        volume.rename(disk)
        failure = reject()
        assert 'mount' in failure and 'deskvm-recovery-source' in failure, failure
        assert sha(disk) == checksum
    finally:
        original.replace(disk)

    marker = lib.root / 'interrupt-mount'
    marker.touch()
    try:
        failure = reject()
        assert 'QA interrupted after verified source mount' in failure, failure
    finally:
        marker.unlink()
    assert sha(disk) == before
    # The caller repeats the whole recovery and export using an unmodified seed.


def scenario(lib):
    install_boot_marker(lib)
    lib.start()
    key=profile['project'](lib)
    state=lib.rpc(key,'acquire',project='fixture',conversation='recovery',request_id='saved-edit',profile='offline',ttl_seconds=600)
    ids={k:state[k] for k in ('session','run')}
    state=until(lambda:lib.rpc(key,'reconnect',**ids)['workspace'],lambda s:s['phase']=='ready',seconds=100)
    saved=lib.rpc(key,'exec',**ids,version=state['version'],operation='saved-edit',
        argv=['python3','-I','-c',"import os,time\nfrom pathlib import Path\nfor i in range(100):\n if Path('recovery-boot-count').exists():break\n time.sleep(.05)\nassert Path('recovery-boot-count').read_text()=='1'\nwith open('recovered.txt','w') as f:f.write('saved before interruption\\n');f.flush();os.fsync(f.fileno())\nos.sync()\n"],timeout=15)
    assert saved['exit_code']==0,saved
    if lib.args.mode=='resumed':
        for index in range(2):
            lib.rpc(None,'lifecycle',session=state['session'],version=state['version'],request_id=f'park-{index}',operation='park')
            state=until(lambda:lib.rpc(key,'reconnect',**ids)['workspace'],lambda s:s['phase']=='parked',seconds=100)
            lib.rpc(None,'lifecycle',session=state['session'],version=state['version'],request_id=f'resume-{index}',operation='resume')
            state=until(lambda:lib.rpc(key,'reconnect',**ids)['workspace'],lambda s:s['phase']=='ready',seconds=100)
            edit=lib.rpc(key,'exec',**ids,version=state['version'],operation=f'after-resume-{index}',argv=['python3','-I','-c',f"import os;from pathlib import Path;Path('resumed.txt').write_text('latest resume {index}');os.sync()"],timeout=10)
            assert edit['exit_code']==0,edit
    if lib.args.mode in ('unreadable','symlink'):
        command="import os;from pathlib import Path;p=Path('sealed');p.mkdir();(p/'private').write_text('must not disappear');p.chmod(0);os.sync()" if lib.args.mode=='unreadable' else "import os;os.symlink('file-0','unsupported-link');os.sync()"
        malformed=lib.rpc(key,'exec',**ids,version=state['version'],operation='unsupported-capture',argv=['python3','-I','-c',command],timeout=10)
        assert malformed['exit_code']==0,malformed
    interrupted_version=state['version']
    pid=worker_pid(lib,state['session'])
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending=pool.submit(lib.cli,'workspace','call',key,data=dict(action='exec',**ids,version=state['version'],operation='unknown',argv=['sleep','60'],timeout=90))
        until(lambda:lib.rpc(key,'reconnect',**ids)['workspace'],lambda s:s['active']=='unknown')
        os.kill(pid,signal.SIGSTOP)
        try:
            lib.stop(crash=True)
            assert pending.result(timeout=10).returncode!=0
            lib.start()
            state=lib.rpc(key,'reconnect',**ids)['workspace'];assert state['phase']=='lost'
            denied=lib.rpc(None,'recover_review',session=state['session'],version=state['version'],denied=True)
            assert 'retired' in denied,denied
        finally:
            os.kill(pid,signal.SIGCONT)
    until(lambda:retired(lib,state['session']),bool,seconds=15)
    with sqlite3.connect(lib.root/'.workspaces/workspaces.sqlite') as db:
        kind,source_key=db.execute('SELECT kind,key FROM workspace_ready_disk WHERE session=?',(state['session'],)).fetchone()
    disk=(lib.root/'.workspaces'/state['session']/'disk') if kind=='live' else (lib.root/'.workspaces/runtime'/state['session']/'attempts'/source_key/'disk')
    before=sha(disk)
    clone_report = None
    if lib.args.mode == 'clone-interruption':
        from check_recovery_clone import interrupt
        clone_report = interrupt(lib, state, disk, before, sha, retired, until)
    if lib.args.mode=='storage-faults':
        storage_faults(lib,state,disk,before)
    started=time.monotonic()
    if lib.args.mode in ('unreadable','symlink'):
        error=lib.rpc(None,'recover_review',session=state['session'],version=state['version'],denied=True)
        assert ('Permission denied' if lib.args.mode=='unreadable' else 'regular files') in error,error
        assert sha(disk)==before
        until(lambda:lib.rpc(None,'capacity')['used_vms'],lambda n:n==0)
        lib.rpc(None,'end',session=state['session'],version=state['version'])
        return dict(whole_capture_rejected=True,reason=error,original_unchanged=True,capacity_released=True)
    capture=lib.rpc(None,'recover_review',session=state['session'],version=state['version'])
    seconds=time.monotonic()-started
    assert capture['recovered'] is True and '+saved before interruption' in capture['patch'],capture
    expected={'recovered.txt','recovery-boot-count'}
    if lib.args.mode=='resumed':expected.add('resumed.txt')
    assert set(capture['files'])==expected,capture['files']
    assert capture['source']['kind']==kind and capture['source']['key']==source_key,capture['source']
    if lib.args.mode=='resumed':assert '+latest resume 1' in capture['patch'] and '+latest resume 0' not in capture['patch']
    assert '+1' in capture['patch'] and '+2' not in capture['patch'],capture['patch']
    assert sha(disk)==before,'The original disk changed'
    unknown=lib.rpc(key,'exec',**ids,version=interrupted_version,operation='unknown',argv=['sleep','60'],timeout=90)
    assert unknown['outcome']=='unknown',unknown
    error=lib.rpc(None,'finalize',session=state['session'],version=state['version'],capture=capture['capture'],review=capture['review'],retention_seconds=3600,denied=True)
    assert 'cannot finalize' in error,error
    destination=lib.root/'recovered.patch'
    lib.rpc(None,'export',session=state['session'],version=state['version'],review=capture['review'],path=str(destination))
    assert destination.read_bytes()==capture['patch'].encode()
    assert lib.rpc(key,'reconnect',**ids)['workspace']['phase']=='lost'
    until(lambda:lib.rpc(None,'capacity')['used_vms'],lambda n:n==0)
    assert not list((lib.root/'.workspaces/runtime'/state['session']/'file-recovery').glob('*/source-disk'))
    ending_fault=lib.args.mode in ('end','revoke','expiry')
    if lib.args.mode=='faults' or ending_fault:
        hold=lib.root/'hold-recovery';hold.touch()
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending=pool.submit(lib.cli,'workspace','owner',data=dict(action='recover_review',session=state['session'],version=state['version']))
            until(lambda:(lib.root/'recovery-helper.json').exists(),bool,seconds=45)
            helper=json.loads((lib.root/'recovery-helper.json').read_text())
            denied=lib.rpc(None,'recover_review',session=state['session'],version=state['version'],denied=True)
            assert 'already running' in denied,denied
            if lib.args.mode=='faults':lib.stop(crash=True)
            elif lib.args.mode=='end':lib.rpc(None,'end',session=state['session'],version=state['version'])
            elif lib.args.mode=='revoke':lib.rpc(None,'revoke',client=state['client'])
            else:
                with sqlite3.connect(lib.root/'.workspaces/workspaces.sqlite') as db:
                    db.execute('UPDATE sessions SET expires=unixepoch()-1 WHERE id=?',(state['session'],))
            assert pending.result(timeout=10).returncode!=0
        hold.unlink()
        until(lambda:retired(lib,state['session']),bool,seconds=15)
        if lib.args.mode=='faults':lib.start()
        until(lambda:lib.rpc(None,'capacity')['used_vms'],lambda n:n==0)
        until(lambda:list((lib.root/'.workspaces/runtime'/state['session']/'file-recovery').glob('*/source-disk')),lambda paths:not paths)
        if lib.args.mode=='faults':assert sha(disk)==before,'Broker EOF changed the original disk'
        else:
            until(lambda:disk.exists(),lambda exists:not exists)
            with sqlite3.connect(lib.root/'.workspaces/workspaces.sqlite') as db:
                assert db.execute('SELECT count(*) FROM captured_reviews WHERE session=?',(state['session'],)).fetchone()[0]==0
        try:os.kill(helper['pid'],0)
        except ProcessLookupError:pass
        else:raise AssertionError('Preparation helper survived its recovery worker')
    if not ending_fault:lib.rpc(None,'end',session=state['session'],version=state['version'])
    error=lib.rpc(None,'export',session=state['session'],version=state['version'],review=capture['review'],path=str(lib.root/'stale.patch'),denied=True)
    assert not (lib.root/'stale.patch').exists()
    return dict(seconds=seconds,changed_files=capture['files'],source=capture['source'],original_unchanged=True,
                clone_interruption=clone_report,
                clone_restart_and_error_fat_and_mount_retry='passed' if lib.args.mode=='storage-faults' else 'not_run',
                startup_marker_unchanged=True,orphan_worker_rejected=True,unknown_preserved=True,
                export_exact=True,finalize_denied=True,stale_export_denied=True,capacity_released=True,
                broker_eof_during_preparation='passed' if lib.args.mode=='faults' else 'not_run',
                access_ended_during_preparation='passed' if ending_fault else 'not_run')


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--binary',type=Path,required=True)
    parser.add_argument('--template',type=Path,required=True)
    parser.add_argument('--work-dir',type=Path,required=True)
    parser.add_argument('--report',type=Path,required=True)
    parser.add_argument('--mode',choices=['basic','resumed','faults','storage-faults','clone-interruption','unreadable','symlink','end','revoke','expiry'],default='basic')
    args=parser.parse_args();args.activity_png=None
    if not __debug__:
        parser.error("Enable Python assertions for the recovery fixture.")
    report={'status':'failed','mode':args.mode};lib=None;root=None
    try:
        args.report.parent.mkdir(parents=True,exist_ok=True)
        args.work_dir.mkdir(parents=True,exist_ok=True)
        report['binary_sha256']=sha(args.binary)
        # macOS Unix socket paths must fit sun_path, including the broker suffix.
        root=Path(tempfile.mkdtemp(prefix='dvm-recover-',dir='/tmp'))
        report['root']=str(root)
        lib=Library(args,root)
        report['checks']=scenario(lib);report['status']='passed'
    except BaseException as error:
        report['error']=repr(error)
        raise
    finally:
        try:
            if lib is not None:
                lib.log.flush()
                args.report.with_suffix('.library.log').write_text((root/'library.log').read_text())
        except Exception as error:
            report['log_error']=repr(error);report['status']='failed'
        finally:
            if lib is not None:
                report['cleanup']=profile['retire'](lib)
            elif root is not None:
                try:
                    profile['remove_retired_root'](root)
                    report['cleanup']={'retired':True,'errors':[]}
                except Exception as error:
                    report['cleanup']={'retired':False,'errors':[repr(error)]}
            else:report['cleanup']={'retired':True,'errors':[]}
        if not report['cleanup']['retired'] or report['cleanup']['errors']:report['status']='failed'
        try:args.report.write_text(json.dumps(report,indent=2)+'\n')
        except Exception as error:report['report_error']=repr(error)
        print(json.dumps(report),flush=True)
    if report['status']!='passed':raise RuntimeError('Recovery fixture or cleanup failed')


if __name__=='__main__':main()
