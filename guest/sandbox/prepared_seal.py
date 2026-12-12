"""Seal only the pristine builder, after cloud-final has completed; never a user VM."""
import os
from pathlib import Path
import shutil
import subprocess
import sys


def run(*args):
    subprocess.run(args, check=True)


def remove(path):
    path = Path(path)
    if path.is_dir() and not path.is_symlink():
        shutil.rmtree(path)
    else:
        path.unlink(missing_ok=True)


recipe, nonce = sys.argv[1:]
if any(len(value) != 64 or any(c not in '0123456789abcdef' for c in value) for value in (recipe, nonce)):
    raise ValueError('Invalid builder identity')
assert Path('/usr/local/lib/deskvm/prepared-recipe').read_text().strip() == recipe

# Stop writers before removing clone-sensitive state. Runtime masks disappear at
# the next boot, so each actual workspace can save its own newly-generated state.
for unit in ('systemd-random-seed.service', 'systemd-machine-id-commit.service'):
    run('systemctl', 'mask', '--runtime', '--now', unit)
cloud_units = {p.name for pattern in ('cloud-*.service', 'cloud-init*.socket')
               for p in Path('/usr/lib/systemd/system').glob(pattern)}
# systemd generates separate vsock/local SSH sockets even when ssh.service and
# ssh.socket are masked. Suppress these on both offline image types.
generators = Path('/etc/systemd/system-generators')
generators.mkdir(exist_ok=True)
(generators / 'systemd-ssh-generator').symlink_to('/dev/null')
for unit in sorted(cloud_units | {'ssh.service', 'ssh.socket', 'systemd-networkd.service',
                                 'sshd-vsock.socket', 'sshd-unix-local.socket',
                                 'systemd-networkd.socket', 'systemd-networkd-wait-online.service',
                                 'systemd-resolved.service'}):
    run('systemctl', 'mask', '--now', unit)
run('systemctl', 'restart', 'systemd-journald.service')
Path('/etc/cloud/cloud-init.disabled').touch()
for name in ('/var/lib/cloud', '/var/lib/systemd/random-seed', '/var/lib/dbus/machine-id',
             '/root/.ssh', '/workspace', '/etc/deskvm-workspace-policy.json',
             '/var/log/cloud-init.log', '/var/log/cloud-init-output.log', '/var/log/journal',
             '/etc/netplan', '/var/lib/systemd/network', '/var/lib/dhcp'):
    remove(name)
for path in Path('/etc/systemd/network').glob('*'):
    remove(path)
for path in Path('/etc/ssh').glob('ssh_host_*'):
    remove(path)
for path in Path('/home').glob('*/.ssh'):
    remove(path)
if subprocess.run(['mountpoint', '-q', '/etc/machine-id']).returncode == 0:
    run('umount', '/etc/machine-id')
Path('/etc/machine-id').write_bytes(b'')
Path('/var/lib/dbus').mkdir(exist_ok=True)
Path('/var/lib/dbus/machine-id').symlink_to('/etc/machine-id')
Path('/etc/hostname').write_text('deskvm-workspace\n')
Path('/etc/systemd/system/deskvm-run.socket.d').mkdir(exist_ok=True)
Path('/etc/systemd/system/deskvm-run.socket.d/prepared.conf').write_text(
    '[Unit]\nRequires=deskvm-workspace-prepare.service\nAfter=deskvm-workspace-prepare.service\n')
Path('/etc/systemd/system/deskvm-run@.service.d').mkdir(exist_ok=True)
Path('/etc/systemd/system/deskvm-run@.service.d/prepared.conf').write_text(
    '[Unit]\nRequires=deskvm-workspace-prepare.service\nAfter=deskvm-workspace-prepare.service\n'
    '[Service]\nExecStartPre=/usr/bin/test -f /run/deskvm-prepare-ready\n')
if Path('/etc/systemd/system/deskvm-browser.socket').is_file():
    run('systemctl', 'disable', '--now', 'greetd.service')
    run('systemctl', '--global', 'mask', 'deskvm-coherence.service')
    Path('/usr/local/lib/deskvm/browser-session').symlink_to('browser-start')
    run('systemctl', 'enable', 'deskvm-browser.socket')
run('systemctl', 'enable', 'deskvm-run.socket')
remove('/usr/local/lib/deskvm/prepared_seal.py')
remove('/etc/systemd/system/deskvm-prepared-seal.service')
os.sync()
# The host also requires a natural Stopped state, and rejects all timeout/cancel
# paths. This builder-only serial device is absent from the published workspace.
with open('/dev/hvc0', 'w') as serial:
    # Other terminal users can emit control sequences with no final newline.
    # Write both boundaries with the record so it occupies its own line.
    serial.write(f'\nDESKVM-PREPARED {recipe} {nonce}\n')
    serial.flush()
run('systemctl', '--no-block', 'poweroff')
