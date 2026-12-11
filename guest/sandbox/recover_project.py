"""Trusted clean-guest recovery service. The source is attached only after boot."""
import json
import os
from pathlib import Path
import stat
import subprocess
import time


def run(*args):
    result = subprocess.run(args, capture_output=True, text=True, timeout=20)
    if result.returncode:
        raise RuntimeError(result.stderr.strip()[:2000] or 'Recovery mount failed')
    return result.stdout


def publish(name, value):
    temporary = Path('/run/deskvm-recovery-' + name + '.tmp')
    temporary.write_text(json.dumps(value))
    temporary.chmod(0o444)
    temporary.replace('/run/deskvm-recovery-' + name + '.json')


def root_identity():
    device = os.stat('/').st_dev
    number = f'{os.major(device)}:{os.minor(device)}'
    actual = Path('/sys/dev/block', number).resolve(strict=True)
    expected = Path('/sys/class/block/vda/vda1').resolve(strict=True)
    if actual != expected or not any(p.startswith('virtio') for p in actual.parts):
        raise ValueError('Recovery did not boot from its clean virtio root')
    return {'device': number, 'sysfs': str(actual),
            'boot_id': Path('/proc/sys/kernel/random/boot_id').read_text().strip()}


def usb_disks():
    disks = []
    for block in Path('/sys/class/block').iterdir():
        path = block.resolve(strict=True)
        if any(p.startswith('usb') and p[3:].isdigit() for p in path.parts) and not (block / 'partition').exists():
            disks.append(block)
    return sorted(disks)


def mount_record(target):
    rows = [line.split() for line in Path('/proc/self/mountinfo').read_text().splitlines()
            if line.split()[4] == target]
    if len(rows) != 1:
        raise ValueError('Recovery mount is missing or ambiguous')
    return rows[0]


def verify(identity, device):
    if root_identity() != identity or len(usb_disks()) != 1:
        raise ValueError('Recovery root, boot or attached devices changed')
    disk = usb_disks()[0]
    partition = disk / (disk.name + '1')
    if partition.joinpath('dev').read_text().strip() != device:
        raise ValueError('Recovery data device changed')
    record = mount_record('/workspace')
    if record[2] != device or not {'ro', 'nodev', 'nosuid', 'noexec'} <= set(record[5].split(',')):
        raise ValueError('Recovery workspace is not the expected read-only mount')


def main():
    try:
        # Fail closed if a future command template adds storage autoactivation.
        for helper in ('/usr/sbin/pvscan', '/usr/sbin/mdadm', '/usr/libexec/udisks2/udisksd',
                       '/usr/lib/udisks2/udisksd', '/usr/sbin/automount'):
            if Path(helper).exists():
                raise ValueError('The recovery image has an unsupported storage autoactivation helper')
        if usb_disks() or run('/usr/sbin/swapon', '--show', '--noheadings').strip():
            raise ValueError('Unexpected removable storage or swap before recovery')
        identity = root_identity()
        nonce = Path('/etc/deskvm-recovery-nonce').read_text().strip()
        publish('ready', {'nonce': nonce, 'identity': identity})
        deadline = time.monotonic() + 60
        while not usb_disks():
            if time.monotonic() >= deadline:
                raise TimeoutError('Recovery data disk was not attached')
            time.sleep(.05)
        disks = usb_disks()
        if len(disks) != 1 or root_identity() != identity:
            raise ValueError('Unexpected recovery data disk or changed root')
        disk = disks[0]
        partition = disk / (disk.name + '1')
        while not partition.exists():
            if time.monotonic() >= deadline:
                raise TimeoutError('Recovery data partition did not appear')
            time.sleep(.05)
        device = partition.joinpath('dev').read_text().strip()
        if device == identity['device'] or partition.joinpath('partition').read_text().strip() != '1':
            raise ValueError('Invalid recovery data partition')
        mount = Path('/run/deskvm-recovery-source')
        mount.mkdir(mode=0o700)
        # Journal replay can write only the private clone. Never use its fstab,
        # labels, hooks or scripts. Every filesystem access remains read-only.
        run('/usr/bin/mount', '-t', 'ext4', '-o', 'ro,nodev,nosuid,noexec',
            '/dev/' + disk.name + '1', str(mount))
        record = mount_record(str(mount))
        if record[2] != device or not {'ro', 'nodev', 'nosuid', 'noexec'} <= set(record[5].split(',')):
            raise ValueError('Recovery source mount options differ')
        project = mount / 'workspace'
        if not stat.S_ISDIR(project.lstat().st_mode):
            raise ValueError('The interrupted disk has no regular workspace directory')
        run('/usr/bin/mount', '--bind', str(project), '/workspace')
        run('/usr/bin/mount', '-o', 'remount,bind,ro,nodev,nosuid,noexec', '/workspace')
        verify(identity, device)
        publish('result', {'ok': True, 'nonce': nonce, 'identity': identity, 'device': device})
    except Exception as error:
        publish('result', {'ok': False, 'error': str(error)[:2500]})


if __name__ == '__main__':
    main()
