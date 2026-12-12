"""Bounded offline owner checks for the DeskVM app on Apple silicon.

Uses a new disposable Library and a fixed, one-shot observer in its test seed.
Never reads or replaces the Mac's clipboard contents. The only paste uses
the synthetic selection first set by the page in the isolated guest.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import secrets
import subprocess
import sys
import tempfile
import time

# No general-purpose service or privileged request handler. This runs once
# during provisioning of this test VM and creates three fixed review fixtures.
OBSERVER = r'''
from pathlib import Path
import json, os, time
assert os.getuid() == 0
assert Path('/run/deskvm-browser-ready').is_file()
workspace = Path('/workspace')
assert (workspace / 'index.html').is_file()
outside = Path('/run/deskvm-owner-fixture')
outside.mkdir(mode=0o755)
(outside / 'outside.txt').write_text('outside-guest-project-QA')
(workspace / 'fixture-link').symlink_to(outside / 'outside.txt')
(workspace / 'fixture-directory').symlink_to(outside, target_is_directory=True)
(workspace / 'fixture-note.txt').write_text('approved-guest-change\n')
for _ in range(450):
    logs = list(Path('/run/user').glob('*/deskvm-browser.log'))
    flags = [line for p in logs for line in p.read_text(errors='replace').splitlines()
             if line.startswith('deskvm-coherence: screencast=')]
    if flags:
        break
    time.sleep(.2)
def entry(p):
    return p.read_text().strip()
ports = [entry(p) for p in Path('/sys/class/virtio-ports').glob('*/name')]
caps = next(line.split()[1] for line in entry(Path('/proc/self/status')).splitlines() if line.startswith('CapEff:'))
state = dict(uid=os.getuid(), effective_caps=int(caps,16)!=0,
             virtio_devices=len(list(Path('/sys/bus/virtio/devices').iterdir())),
             spice_present=any('spice' in port.lower() for port in ports),
             console_port_count=len(ports), bridge=flags,
             fixture_owner=(workspace / 'fixture-note.txt').stat().st_uid)
temp = outside / 'observer.tmp'
temp.write_text(json.dumps(state))
temp.chmod(0o444)
temp.rename(outside / 'observed.json')
'''

HTML = r'''<!doctype html><meta charset=utf-8>
<style>textarea{position:fixed;inset:0;width:100%;height:100%;font:32px sans-serif}</style>
<textarea id="field">TOKEN</textarea>
<script>
const field = document.getElementById("field"), token = field.value;
let clicks=0,copies=0,pastes=0,typed=0,local=false;
function show(){ document.title='qa|'+JSON.stringify({clicks,copies,pastes,local,typed}); }
field.addEventListener("click",()=>{ clicks++; field.select(); show(); });
field.addEventListener("copy", e=>{
    e.preventDefault(); e.clipboardData.setData("text/plain",token); copies++; show();
});
field.addEventListener("paste", e=>{
    e.preventDefault(); local=e.clipboardData.getData("text/plain")===token; pastes++; show();
});
field.addEventListener("keydown",e=>{if(e.key==='h'){typed++; show();}});
show();
</script>'''


def prepare(lib):
    # Reuse DeskVM's normal seed builder. Only add the observer to user-data
    # inside this temporary Library after browser provisioning.
    helpers = lib.root / 'helpers'
    helpers.mkdir()
    wrapper = helpers / 'hdiutil'
    script = r'''#!/usr/bin/env python3
import os,sys,pathlib
seed=pathlib.Path(sys.argv[-1]).resolve()
root=pathlib.Path(os.environ['DESKVM_ROOT']).resolve()
if seed.name=='seed' and seed.is_relative_to(root) and (seed/'user-data').is_file():
    path=seed/'user-data'
    data=path.read_text()
    if '/usr/local/lib/deskvm/browser-provision]' in data:
        assert data.count('runcmd:\n')==1
        extra='  - path: /usr/local/lib/deskvm/check-owner.py\n    permissions: "0600"\n    content: |\n'
        extra+=''.join('      '+line+'\n' for line in OBSERVER.splitlines())
        data=data.replace('runcmd:\n',extra+'runcmd:\n')
        path.write_text(data+'  - [systemd-run, --no-block, --unit=deskvm-fixture, /usr/bin/python3, -I, /usr/local/lib/deskvm/check-owner.py]\n')
os.execv('/usr/bin/hdiutil',['/usr/bin/hdiutil',*sys.argv[1:]])
'''.replace("OBSERVER.splitlines()", repr(OBSERVER)+".splitlines()")
    compile(OBSERVER,'observer','exec')
    compile(script,'wrapper','exec')
    wrapper.write_text(script)
    wrapper.chmod(0o700)
    lib.env.update(PATH=str(helpers)+':'+lib.env['PATH'], DESKVM_PREPARED_OS='0')
    lib.env.pop('DESKVM_DIRECT_BOOT_FIXTURE',None)


def generation():
    value = subprocess.check_output(['osascript','-l','JavaScript','-e',
        'ObjC.import("AppKit"); $.NSPasteboard.generalPasteboard.changeCount'],text=True)
    return int(value.strip())


def check(lib, until, browser, record):
    token = 'deskvm-local-' + secrets.token_hex(12)
    key, _ = browser(lib, HTML.replace('TOKEN',token))
    src = lib.root / 'web-project'
    original = (src / 'index.html').read_bytes()
    outside = lib.root / 'owner-only.txt'
    guard = secrets.token_bytes(48)
    outside.write_bytes(guard)
    start = lib.rpc(key,'acquire',project='web',conversation='qa',request_id='check',
                    ttl_seconds=720,run_seconds=600,profile='offline')
    ref = {k:start[k] for k in ('session','run')}
    def status():
        return lib.rpc(key,'reconnect',**ref)['workspace']
    s = until(status,lambda row:row['phase'] not in ('preparing','queued'),seconds=180)
    assert s['phase']=='ready' and s['owner']=='agent',s['detail']
    session = s['session']
    live = lib.root / '.workspaces' / session
    assert live.is_dir()
    def lease(owner,version):
        return dict(session=session, version=version, **({} if owner else {'run':ref['run']}))
    def call(actor,action,**values):
        owner,version=actor
        return lib.rpc(None if owner else key, action, **lease(owner,version), **values)
    def command(actor,op,args,**extra):
        return call(actor,'exec',operation=op,argv=args,timeout=30,**extra)
    agent = (False,s['version'])
    probe = command(agent,'observe-guest',['python3','-I','-c',"""
from pathlib import Path
import os,time,json
f=Path('/run/deskvm-owner-fixture/observed.json')
for _ in range(100):
    if f.exists(): break
    time.sleep(.1)
report=json.loads(f.read_text())
report['runner_uid']=os.getuid()
print(json.dumps(report))
"""])
    assert probe['exit_code']==0,probe['stderr'][:300]
    devices = json.loads(probe['stdout'])
    print('Observed guest configuration',devices,flush=True)
    assert devices['runner_uid']!=0 and devices['uid']==devices['fixture_owner']==0
    assert devices['effective_caps'] and devices['virtio_devices']>0
    assert not devices['spice_present'] and devices['console_port_count']==0
    assert devices['bridge'] and all(v == 'deskvm-coherence: screencast=true fake_input=true clipboard=none'
                                     for v in devices['bridge'])
    record('Root observer saw a managed bridge with clipboard disabled and no guest SPICE port', devices)

    def page(actor):
        view=call(actor,'window_observe')
        title=view['title']
        if 'qa|' not in title: return {}
        value = json.JSONDecoder().raw_decode(title.split('qa|',1)[1])[0]
        return dict(value,window=view['window'])
    first=until(lambda:page(agent),bool,seconds=25)
    window=first['window']
    def event(actor,op,item,**extra):
        return call(actor,'window_input',operation=op,window=window,event=item,**extra)
    def chord(actor,prefix,code):
        for i,(k,pressed) in enumerate([(29,True),(code,True),(code,False),(29,False)]):
            event(actor,prefix+str(i),dict(type='key',code=k,pressed=pressed))
    def wait_for(actor,field,n):
        value=until(lambda:page(actor),lambda v:v.get(field)==n,seconds=12)
        assert value['window']==window
        return value
    click = dict(type='click',x=170,y=190)
    event(agent,'select',click)
    wait_for(agent,'clicks',1)
    before=generation()
    chord(agent,'copy',46)
    wait_for(agent,'copies',1)
    time.sleep(1.3)
    assert generation()==before,'Host clipboard changed; check is inconclusive, do not attribute to the VM.'
    chord(agent,'paste',47)
    assert wait_for(agent,'pastes',1)['local']
    time.sleep(.7)
    assert generation()==before,'Host clipboard changed during passive observation.'
    record('Firefox copied and pasted the generated selection locally while the Mac change count stayed fixed')

    # Cross both edges of the handoff with the old scope and with the current
    # version but wrong actor. Confirm exact visible effects in this same window.
    held=lib.rpc(None,'take',session=session,version=s['version'])
    person=(True,held['version'])
    for who,prefix in ((agent,'old'),((False,held['version']),'wrong-owner')):
        event(who,prefix+'-pointer',click,denied=True)
        event(who,prefix+'-key',dict(type='key',code=35,pressed=True),denied=True)
        command(who,prefix+'-write',['touch','unapproved'],denied=True)
        call(who,'window_observe',denied=True)
    event(person,'person-click',click)
    actual=wait_for(person,'clicks',2)
    assert actual['typed']==0
    assert command(person,'check-file',['test','!','-e','unapproved'])['exit_code']==0
    returned=lib.rpc(None,'return',session=session,version=held['version'],note='Continue')
    resumed=(False,returned['version'])
    event(person,'late-owner-click',click,denied=True)
    event(agent,'late-agent-click',click,denied=True)
    event(resumed,'resumed-click',click)
    for down in (True,False):
        event(resumed,'key-'+str(down),dict(type='key',code=35,pressed=down))
    seen=wait_for(resumed,'typed',1)
    assert seen['clicks']==3
    record('Denied stale controls across takeover and return with exact click, key and file effects',seen)

    held=lib.rpc(None,'take',session=session,version=returned['version'])
    person=(True,held['version'])
    for label,path in (('directory','fixture-directory'),('file','fixture-link')):
        err=call(person,'review',denied=True)
        assert 'regular files' in err or 'symlink' in err.lower(),err[:300]
        assert command(person,'remove-'+label,['unlink',path])['exit_code']==0
    review=call(person,'review')
    assert review['files']==['fixture-note.txt'],review['files']
    assert 'approved-guest-change' in review['patch'] and 'outside-guest-project-QA' not in review['patch']
    export=lib.root/'selected.patch'
    alias=lib.root/'existing-link'
    alias.symlink_to(outside)
    call(person,'export',path=str(alias),review=review['review'],denied=True)
    assert alias.is_symlink() and outside.read_bytes()==guard
    owner_request=dict(action='export',session=session,version=held['version'],
                       path=str(export),review=review['review'])
    denial=lib.rpc(key,'owner',command=owner_request,denied=True)
    assert denial=='Owner permission required.',denial
    assert not export.exists()
    event(resumed,'old-export-click',click,denied=True)
    saved=call(person,'export',path=str(export),review=review['review'])
    assert export.read_bytes()==review['patch'].encode() and saved['bytes']==export.stat().st_size
    call(person,'export',path=str(export),review=review['review'],denied=True)
    assert not list(lib.root.glob('.deskvm-export-*'))
    assert (src/'index.html').read_bytes()==original and not (src/'fixture-note.txt').exists()
    assert not subprocess.check_output(['git','-C',src,'status','--porcelain'])
    assert outside.read_bytes()==guard
    record('Rejected root-created file and directory links and existing destinations. Only the owner saved the exact single-file patch',dict(patch_bytes=saved['bytes']))

    private=lib.rpc(None,'keep',session=session,version=held['version'])
    mine=(True,private['version'])
    assert status()['phase']=='retained'
    for who,prefix in ((resumed,'old'),((False,private['version']),'current')):
        call(who,'window_observe',denied=True)
        event(who,prefix+'-post-keep',click,denied=True)
        command(who,prefix+'-late-write',['touch','late-file'],denied=True)
    assert command(mine,'private-state',['test','!','-e','late-file'])['exit_code']==0
    call(person,'export',path=str(lib.root/'late.patch'),review=review['review'],denied=True)
    assert not (lib.root/'late.patch').exists()
    event(mine,'private-click',click)
    final=wait_for(mine,'clicks',4)
    assert final['typed']==1 and final['local']
    record('Keep blocked both prior and current-version harness requests and stale exports in the same Firefox document',final)
    lib.rpc(None,'end',session=session,version=private['version'])
    until(lambda:lib.rpc(None,'capacity'), lambda x:x['used_vms']==0,seconds=50)
    until(lambda: not live.exists(),bool,seconds=18)
    assert export.read_bytes()==review['patch'].encode() and outside.read_bytes()==guard
    record('End released capacity and deleted the guest without changing the selected export or host canary')


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for k in ('repo','binary','template','desktop-template','browser-pack','output'):
        parser.add_argument('--'+k,type=Path,required=True)
    args=parser.parse_args()
    tools=args.repo.resolve()/'tools'
    sys.path.insert(0,str(tools))
    from check_workspace_browser import prepare_browser_project
    fixture=runpy.run_path(str(tools/'test-workspaces.py'))
    checks=[]
    report = dict(app_sha256=hashlib.sha256(args.binary.read_bytes()).hexdigest(),
                  fixture_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
                  result='incomplete',checks=checks)
    def persist():
        args.output.write_text(json.dumps(report,indent=2)+'\n')
    def record(name,detail=None):
        checks.append(dict(check=name,detail=detail))
        persist()
        print('PASS:',name,flush=True)
    if not __debug__:
        raise RuntimeError('Run the checks without Python optimization')
    assert not args.output.exists()
    persist()
    with tempfile.TemporaryDirectory(prefix='dvm-owner-',dir='/tmp') as tmp:
        lib=fixture['Library'](args,Path(tmp))
        try:
            prepare(lib)
            lib.start()
            check(lib,fixture['until'],prepare_browser_project,record)
        finally:
            if lib.process and lib.process.poll() is None:
                try:
                    for row in lib.rpc(None,'activity'):
                        if row['phase'] not in ('ended','expired','finalized'):
                            lib.rpc(None,'end',session=row['session'],version=row['version'])
                finally:
                    lib.stop()
            lib.log.close()
    report['result']='passed'
    persist()
