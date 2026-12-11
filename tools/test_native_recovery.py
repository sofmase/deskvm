"""Use the real Library and macOS Save panels with only a generated private project."""
import argparse
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

from workspace_ui_navigation import reveal

fixture = runpy.run_path(str(Path(__file__).with_name('test-workspace-file-recovery.py')))
Library, until, profile = fixture['Library'], fixture['until'], fixture['profile']


def panel_action(process, button):
    """Click only a visible button in the fixture process's own Save panel."""
    assert process.poll() is None
    script = '''on run argv
        set testPid to (item 1 of argv) as integer
        set choice to item 2 of argv
        tell application "System Events" to tell (first process whose unix id is testPid)
            set frontmost to true
            delay 0.25
            if not frontmost or name of window 1 is not "Save" then error "Test panel lost focus"
            if (exists sheet 1 of window 1) then error "Unexpected sheet"
            click button choice of splitter group 1 of window 1
        end tell
    end run'''
    subprocess.run(['osascript', '-e', script, str(process.pid), button], check=True, timeout=15)


def check(lib, args):
    def start(folder):
        path = lib.root / folder
        path.mkdir(mode=0o700)
        lib.start()

    start('live')
    key = profile['project'](lib)
    session = lib.rpc(key, 'acquire', project='fixture', conversation='native-recovery',
                      request_id='save', profile='offline', ttl_seconds=900)
    sid = session['session']
    scope = dict(session=sid, run=session['run'])
    disk = lib.root / '.workspaces' / sid / 'disk'

    def state():
        return lib.rpc(key, 'reconnect', **scope)['workspace']

    def ui(action='inspect', **fields):
        reply = json.loads(lib.cli('workspace-ui', json.dumps(dict(action=action, **fields))).stdout)
        assert reply['ok'], reply
        return reply['result']

    def press(action):
        reveal(ui, action, sid)
        version = state()['version']
        def button():
            return next((b for b in ui()['actions'] if b['session'] == sid and b['version'] == version
                         and b['action'] == action and b['enabled']), None)
        ui('press', tag=until(button, bool)['tag'])

    def modal():
        return ui()['modal']

    def answer(button):
        dialog = until(modal, lambda m: m and button in m['buttons'])
        ui('answer', window=dialog['window'], button=button)
        return dialog

    def save_panel():
        dialog = modal()
        return dialog and dialog['save_panel']

    def review(recovery, folder, cancel):
        press('recover_review' if recovery else 'review')
        if recovery:
            answer('Recover files')
        dialog = answer('Save patch…')
        assert ('Recovered project files' if recovery else 'Review workspace changes') in dialog['text']
        patch, = [t.encode() for t in dialog['text'] if t.startswith('diff --git')]
        assert b'+draft from the harness' in patch
        name = f'workspace-{sid[:8]}.patch'
        until(save_panel, lambda p: p and p['name'] == name, seconds=10)
        # The system panel can ignore the test process's HOME and start in
        # Documents. Only allow an explicit test destination and random name.
        time.sleep(.6)
        panel = save_panel()
        destination = Path(panel['directory']).resolve() / panel['name']
        expected = args.export_dir.resolve() / name
        assert destination == expected, 'Select the QA export directory in the Save panel'
        assert not destination.exists() and not destination.is_symlink()
        if cancel:
            panel_action(lib.process, 'Cancel')
            until(modal, lambda m: m is None)
            assert not destination.exists()
        else:
            assert panel == save_panel()
            panel_action(lib.process, 'Save')
            result = answer('OK')
            assert 'Patch saved' in result['text'], result['text']
            until(modal, lambda m: m is None)
            assert destination.is_file() and not destination.is_symlink()
            assert destination.read_bytes() == patch
            # Retire only the exact patch that the fixture just saved.
            destination.rename(folder / name)
        return patch

    def walkthrough(recovery):
        folder = lib.root / ('recovered' if recovery else 'live')
        preview = review(recovery, folder, True)
        assert review(recovery, folder, False) == preview
        print('PASS:', folder.name, 'review, Cancel, Save and exact displayed patch', len(preview), 'bytes', flush=True)
        return preview

    ready = until(state, lambda s: s['phase'] == 'ready', seconds=100)
    result = lib.rpc(key, 'exec', **scope, version=ready['version'], operation='edit',
                     argv=['sh', '-c', 'echo "draft from the harness" > draft.txt && sync'], timeout=15)
    assert result['exit_code'] == 0
    lib.cli('activity').check_returncode()
    press('take')
    until(state, lambda s: s['owner'] == 'human')
    original = walkthrough(False)
    lib.stop(crash=True)
    until(lambda: fixture['retired'](lib, sid), bool)
    start('recovered')
    lost = until(state, lambda s: s['phase'] == 'lost')
    before = fixture['sha'](disk)
    lib.cli('activity').check_returncode()
    press('recover_review')
    answer('Cancel')
    until(modal, lambda m: m is None)
    assert lib.rpc(None, 'capacity')['used_vms'] == 0
    assert fixture['sha'](disk) == before
    print('PASS: recovery confirmation Cancel left the interrupted disk intact', flush=True)
    assert walkthrough(True) == original
    assert fixture['sha'](disk) == before and state()['phase'] == 'lost'
    assert not (lib.root / 'project' / 'draft.txt').exists()
    lib.rpc(None, 'end', session=sid, version=lost['version'])
    print('PASS: identical live and recovered exports, original guest disk and host project preserved', flush=True)


if __name__ == '__main__':
    if not __debug__:
        raise RuntimeError('Native QA requires Python assertions.')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--template', type=Path, required=True)
    parser.add_argument('--export-dir', type=Path, required=True, help='Expected native Save directory. The test refuses other locations.')
    args = parser.parse_args()
    args.activity_png = None
    lib = Library(args, Path(tempfile.mkdtemp(prefix='dvm-native-', dir='/tmp')))
    try:
        check(lib, args)
    except BaseException:
        lib.stop(crash=True)
        raise
    finally:
        cleanup = profile['retire'](lib)
        assert cleanup['retired'] and not cleanup['errors'], cleanup
