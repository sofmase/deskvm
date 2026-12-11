"""Exercise separate agent, human-help and deletion deadlines on disposable Mac guests."""
import argparse
import asyncio
import json
from pathlib import Path
import runpy
import shutil
import sqlite3
import subprocess
import tempfile

from test_retained_mcp import Library, connect, fixture, lease, scope, settings
from workspace_ui_navigation import reveal

until = fixture['until']


def owner(state):
    return {k: state[k] for k in ('session', 'version')}


async def check(lib):
    key, client = lib.pair('Time limits')
    config = settings(lib, key, 'project-a')
    adapters = Path(config.args[0]).parents[1]
    if lib.binary.parent.name == 'MacOS':
        adapters = lib.binary.parents[1] / 'Resources/integrations'
        config.args[:1] = ['-B', str(adapters / 'mcp/deskvm_mcp.py')]

    def state(s):
        return lib.rpc(key, 'reconnect', **scope(s))['workspace']

    def native(s):
        return next(row for row in lib.rpc(None, 'activity') if row['session'] == s['session'])

    def age(s, clock):
        # Simulate sleep in this one private journal. The normal help test
        # below uses wall time and does not change the persisted timestamps.
        sql = {'run': 'UPDATE workspace_deadlines SET run_until=unixepoch()-1 WHERE session=?',
               'help': 'UPDATE workspace_deadlines SET help_until=unixepoch()-1 WHERE session=?',
               'delete': 'UPDATE sessions SET expires=unixepoch()-1 WHERE id=?',
               'warning': 'UPDATE sessions SET expires=unixepoch()+45 WHERE id=?'}
        with sqlite3.connect(lib.root / '.workspaces/workspaces.sqlite') as db:
            assert db.execute(sql[clock], (s['session'],)).rowcount == 1

    def ui(action='inspect', **params):
        result = json.loads(lib.cli('workspace-ui', json.dumps(dict(action=action, **params))).stdout)
        assert result['ok'], result
        return result['result']

    def snapshot(name):
        if lib.args.screenshots:
            lib.args.screenshots.mkdir(parents=True, exist_ok=True)
            lib.cli('snap').check_returncode()
            shutil.copyfile(lib.root / '.snap-activity.png', lib.args.screenshots / (name + '.png'))

    def press(s, action, confirmation):
        reveal(ui, action, s['session'])
        def button():
            return next((b for b in ui()['actions'] if b['session']==s['session'] and b['action']==action
                         and b['enabled'] and b['version']==s['version']), None)
        selected = until(button, bool)
        if action == 'extend':
            view = ui()
            assert view['activity_text'].count('Continue?') == 1
            assert sum(b['action'] == 'return' and b['enabled'] and b['in_view'] for b in view['actions']) == 1
        snapshot('before-' + action)
        ui('press', tag=selected['tag'])
        view = until(ui, lambda v: v['modal'] and confirmation in v['modal']['buttons'])
        ui('answer', window=view['modal']['window'], button=confirmation)
        return until(lambda: native(s), lambda v: v['version'] > s['version'])

    def finish(s):
        lib.rpc(None, 'end', **owner(native(s)))
        until(lambda:lib.rpc(None, 'capacity'), lambda c:c['used_vms']==0)

    async with connect(config) as harness:
        params = dict(request_id='first', ttl_seconds=600, run_seconds=400)
        first = await harness.ready(await harness.call('acquire_workspace', **params))
        assert first['expires']-first['run_expires']==200
        await harness.call('acquire_workspace', **{**params,'run_seconds':399}, denied=True)
        await harness.call('acquire_workspace', request_id='invalid', ttl_seconds=60, run_seconds=80, denied=True)
        saved = await harness.command(first, 'write', ['sh', '-c', 'echo work > draft; cat /proc/sys/kernel/random/boot_id'])
        assert saved['exit_code']==0
        ask = dict(lease=lease(first), operation='choose', question='Pick a layout', help_seconds=6)
        result = await harness.call('ask_workspace_human', **ask)
        assert result['help_expires'] < first['run_expires']
        again = await harness.call('ask_workspace_human', **ask)
        assert again == result
        await harness.call('ask_workspace_human', **{**ask, 'help_seconds':60}, denied=True)
        waiting = state(first)
        assert any(i['kind']=='run_deadline' for i in lib.rpc(None,'attention'))
        took = lib.rpc(None,'take',**owner(waiting))
        stopped = until(lambda:state(first),lambda s:s['phase']=='retained',seconds=18)
        assert stopped['run_stopped']=='help_expired' and stopped['stopped_request']=='choose', stopped
        assert stopped['expires']==first['expires']
        decision = await harness.call('workspace_decision',workspace=scope(first),request_id='choose')
        assert decision['outcome']=='help_expired' and 'lease' not in decision
        assert (await harness.call('workspace_decision',workspace=scope(first),request_id='other'))['outcome']=='superseded'
        assert (await harness.call('acquire_workspace',**params))==stopped
        held=native(first)
        assert held['phase']=='ready' and held['owner']=='human' and not held['pending']
        assert not any(i['kind'] in ('run_deadline','help') for i in lib.rpc(None,'attention'))
        lib.rpc(None,'return',**owner(took),note='late',denied=True)
        lib.rpc(None,'return',**owner(held),note='late',denied=True)
        lib.rpc(None,'resolve_link',url=result['activity_url'],denied=True)
        lib.rpc(key,'exec',**lease(first),operation='write',argv=['sh','-c','echo work > draft; cat /proc/sys/kernel/random/boot_id'],timeout=60,denied=True)
        await harness.command(held, 'old', ['true'], denied=True)
        lib.rpc(key,'release',**lease(held),denied=True)
        private = lib.rpc(None,'exec', **owner(held), operation='owner-only',timeout=10,
                          argv=['sh','-c','cat draft /proc/sys/kernel/random/boot_id; echo owner-private'])
        assert private['stdout']=='work\n'+saved['stdout']+'owner-private\n'
        update = lib.rpc(key,'reconnect',**scope(first))
        assert [e['kind'] for e in update['events']]==['run_stopped']
        assert 'owner-' not in json.dumps(update)
        assert lib.rpc(key,'reconnect',**scope(first),after=update['events'][0]['seq'])['events']==[]
        print('PASS: real MCP help timeout, late handback refusal, replay, scoped result and private same-boot continuation')
        extended=lib.rpc(None,'extend',**owner(held),seconds=90)
        assert extended['expires']==held['expires']+90 and extended['run_expires']==held['run_expires']
        assert state(first)['phase']=='retained'
        lib.rpc(None,'extend',**owner(held),seconds=90,denied=True)
        lib.rpc(None,'extend',**owner(extended),seconds=86400,denied=True)
        lib.rpc(None, 'capacity', limits=dict(max_vms=1, memory_gib=2))
        queued = await harness.call('acquire_workspace', request_id='queued', ttl_seconds=600, run_seconds=120)
        assert queued['phase'] == 'queued'
        age(queued, 'run')
        assert state(queued)['phase'] == 'expired'
        assert not (lib.root / '.workspaces' / queued['session']).exists()
        assert lib.rpc(None, 'capacity')['used_vms'] == 1
        print('PASS: a queued run with no usable state expires without taking capacity from a private guest')
        age(first,'warning')
        assert any(i['kind']=='deletion' for i in lib.rpc(None,'attention'))
        age(first,'delete')
        assert state(first)['phase']=='expired'
        lib.rpc(None,'exec',**owner(extended),operation='late',argv=['true'],timeout=5,denied=True)
        until(lambda:(lib.root/'.workspaces'/first['session']).exists(),lambda exists:not exists)
        print('PASS: owner-only extension, stale and over-ceiling rejection, warning and hard deletion')

        s=await harness.ready(await harness.call('acquire_workspace',request_id='buttons',ttl_seconds=1200,run_seconds=200))
        await harness.call('ask_workspace_human',lease=lease(s),operation='confirm',question='Continue?',help_seconds=90)
        held=lib.rpc(None,'take',**owner(state(s)))
        lib.cli('activity').check_returncode()
        longer=press(held,'extend','Extend')
        assert longer['help_expires']==held['help_expires']+900 and longer['run_expires']==longer['help_expires']
        assert longer['expires']==held['expires']
        returned=lib.rpc(None,'return',**owner(longer),note='yes')
        assert returned['help_expires'] is None
        assert (await harness.call('workspace_decision',workspace=scope(s),request_id='confirm'))['outcome']=='ready'
        held=lib.rpc(None,'take',**owner(returned))
        kept=press(held,'keep','Keep workspace')
        assert kept['owner']=='human' and kept['run_stopped']=='kept'
        until(ui,lambda view:'Kept for you' in '\n'.join(view['activity_text']))
        snapshot('private')
        assert not any(b['action'] in ('keep','return') for b in ui()['actions'])
        lib.rpc(key,'lifecycle',**lease(kept),operation='park',request_id='forbidden',denied=True)
        finish(s)
        print('PASS: Library Extend kept the pending answer valid, Keep workspace permanently closed the harness')

        s=await harness.ready(await harness.call('acquire_workspace',request_id='active',ttl_seconds=900,run_seconds=150))
        start=await harness.command(s,'long',['sh','-c','echo start; sleep 90; touch forbidden'],stream=True,timeout=100)
        assert start['outcome']=='pending'
        until(lambda:lib.rpc(key,'command_output',**lease(s),operation='long'),lambda p:'start' in p['stdout'])
        age(s,'run')
        assert state(s)['run_stopped']=='run_expired'
        held=until(lambda:native(s),lambda v:v['owner']=='human' and not v['active'],seconds=15)
        assert held['last_command']['outcome'] == 'canceled', held['last_command']
        lib.rpc(key,'command_output',**lease(s),operation='long',denied=True)
        assert lib.rpc(None,'exec',**owner(held),operation='safe',argv=['test','!','-e','forbidden'],timeout=5)['exit_code']==0
        finish(s)
        print('PASS: run timeout cancels a streamed operation and retires its cursor while the VM stays usable')

    if lib.args.harness_python:
        subprocess.run([lib.args.harness_python,'-B','-c',DEEP,str(adapters/'langchain'),str(lib.binary),str(key)],
                       check=True,env=lib.env,timeout=150)
        finish(next(row for row in lib.rpc(None, 'activity') if row['conversation'] == 'deep'))
    project_review(lib, age, native)
    await parked(lib,key,client,age,native,state)


def project_review(lib, age, native):
    create_project = runpy.run_path(str(Path(__file__).with_name('profile-workspace-startup.py')))['project']
    key = create_project(lib)
    s = lib.rpc(key, 'acquire', project='fixture', conversation='review', request_id='overnight',
                profile='offline', ttl_seconds=900, run_seconds=300)

    def reconnect():
        return lib.rpc(key, 'reconnect', **scope(s))['workspace']

    live = until(reconnect, lambda row: row['phase'] == 'ready', seconds=120)
    command = ['sh', '-c', 'echo canary > draft.txt']
    assert lib.rpc(key, 'exec', **lease(live), operation='draft', argv=command, timeout=5)['exit_code'] == 0
    lib.rpc(key, 'report_task', **lease(live), revision=1, state='completed', summary='Draft ready')
    age(live, 'run')
    assert reconnect()['phase'] == 'retained'
    held = native(live)
    assert held['owner'] == 'human' and not held['task']['fresh']
    review = lib.rpc(None, 'review', **owner(held))
    assert '+canary' in review['patch']
    saved = lib.root / 'reviewed.patch'
    output = lib.rpc(None, 'export', **owner(held), review=review['review'], path=str(saved))
    expected = review['patch'].encode()
    assert saved.read_bytes() == expected and output['bytes'] == len(expected)
    age(live, 'delete')
    late = lib.root / 'late.patch'
    lib.rpc(None, 'export', **owner(held), review=review['review'], path=str(late), denied=True)
    assert reconnect()['phase'] == 'expired'
    assert not late.exists() and not list(lib.root.glob('.deskvm-export-*'))
    assert saved.read_bytes() == expected and not (lib.root / 'project/draft.txt').exists()
    until(lambda: lib.rpc(None, 'capacity'), lambda c: c['used_vms'] == 0)
    print('PASS: completed project kept for owner review, byte-exact export, simulated overnight expiry and intact source')


async def parked(lib,key,client,age,native,state):
    s=lib.rpc(key,'acquire',request_id='park',conversation='park',project='project-a',
              profile='offline',ttl_seconds=1200,run_seconds=600)
    s=until(lambda:state(s),lambda v:v['phase']=='ready',seconds=100)
    lib.rpc(key,'ask',**lease(s),operation='park-help',question='Choose',help_seconds=300)
    lib.rpc(None,'lifecycle',**owner(state(s)),operation='park',request_id='save')
    until(lambda:state(s),lambda v:v['phase']=='parked',seconds=180)
    lib.stop(crash=True)
    age(s,'help')
    lib.start()
    assert state(s)['phase']=='retained'
    parked=native(s)
    assert parked['phase']=='parked'
    lib.rpc(key,'lifecycle',**lease(parked),operation='resume',request_id='late',denied=True)
    lib.rpc(None,'lifecycle',**owner(parked),operation='resume',request_id='resume')
    held=until(lambda:native(s),lambda v:v['phase']=='ready' and v['owner']=='human',seconds=180)
    assert not held['pending'] and held['run_stopped']=='help_expired'
    assert lib.rpc(None,'exec',**owner(held),argv=['true'],operation='owner',timeout=10)['exit_code']==0
    lib.rpc(None,'revoke',client=client)
    until(lambda:lib.rpc(None,'capacity'),lambda c:c['used_vms']==0)
    assert not (lib.root/'.workspaces/runtime'/s['session']).exists()
    print('PASS: expired parked question across broker restart, private resume and revocation cleanup')


DEEP="""
import sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from deskvm_backend import Client, RunStopped
client=Client(Path(sys.argv[2]),Path(sys.argv[3]),'project-a','deep')
vm=client.acquire('limits',ttl_seconds=600,run_seconds=300)
result=vm.human_help_tool().invoke(dict(question='Continue?',help_seconds=3))
try:
    vm.await_decision(result['request'],timeout=15)
except RunStopped as error:
    assert error.reason=='help_expired' and error.request==result['request']
else:
    raise AssertionError('A deadline cannot answer a human question')
print('PASS: Deep Agents receives a terminal help outcome without an agent lease')
"""


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',type=Path,required=True)
    parser.add_argument('--template',type=Path,required=True)
    parser.add_argument('--harness-python',type=Path)
    parser.add_argument('--screenshots', type=Path)
    options=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='dvm-times-',dir='/tmp') as scratch:
        lib=Library(options,Path(scratch))
        try:
            lib.start()
            asyncio.run(check(lib))
        finally:
            if lib.process.poll() is None:
                for s in lib.rpc(None,'activity'):
                    if s['phase'] not in ('expired','ended','finalized'):
                        lib.rpc(None,'end',**owner(s))
            lib.stop()
            lib.log.close()
