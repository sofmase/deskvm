"""Initialize one offline command clone before exposing its restricted socket."""
import json
import os
from pathlib import Path
import pwd
import re
import shutil
import subprocess


def unique_fields(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            raise ValueError('Duplicate configuration field')
        value[key] = item
    return value


def decode(data, recipe):
    if len(data) > 4096:
        raise ValueError('Oversized workspace configuration')
    config = json.loads(data, object_pairs_hook=unique_fields)
    if (not isinstance(config, dict)
            or set(config) - {'env'} != {'schema', 'recipe', 'read_only', 'baseline'}
            or not isinstance(config.get('env', {}), dict)
            or type(config['schema']) is not int or config['schema'] != 1
            or type(config['read_only']) is not bool
            or config['recipe'] != recipe
            or (config['baseline'] is not None and
                (not isinstance(config['baseline'], str) or
                 re.fullmatch('[0-9a-f]{64}', config['baseline']) is None))):
        raise ValueError('Invalid workspace configuration')
    return config


def initialize():
    source = Path('/run/deskvm-source')
    source.mkdir(mode=0o700)
    subprocess.run(['mount', '-t', 'iso9660', '-o', 'ro,nodev,nosuid,noexec',
                    '/dev/vdb', str(source)], check=True)
    try:
        with (source / 'launch.json').open('rb') as stream:
            data = stream.read(4097)
        config = decode(data, Path('/usr/local/lib/deskvm/prepared-recipe').read_text().strip())
        # Block until this fresh kernel's random generator is initialized.
        os.getrandom(32)
        user = pwd.getpwnam('deskvm-runner')
        root = Path('/workspace')
        root.mkdir(mode=0o700, exist_ok=True)
        if root.is_symlink() or any(root.iterdir()):
            raise ValueError('Workspace is not a clean clone')
        os.chown(root, user.pw_uid, user.pw_gid)
        root.chmod(0o700)
        policy = Path('/etc/deskvm-workspace-policy.json')
        with policy.open('x') as stream:
            json.dump({'read_only': config['read_only'], 'env': config.get('env', {})}, stream)
        policy.chmod(0o444)
        if config['baseline'] is not None:
            archive = source / 'baseline.gz'
            if archive.stat().st_size > 36 * 1024 * 1024:
                raise ValueError('Oversized project archive')
            shutil.copyfile(archive, '/run/deskvm-import.gz')
            Path('/run/deskvm-import.gz').chmod(0o444)
            subprocess.run(['runuser', '-u', 'deskvm-runner', '--', '/usr/bin/python3', '-I',
                            '/usr/local/lib/deskvm/import_project.py', config['baseline']], check=True)
            Path('/run/deskvm-import-ready').touch(mode=0o444)
    finally:
        subprocess.run(['umount', str(source)], check=True)
    # Also required for no-project calls; never inherit builder success as readiness.
    Path('/run/deskvm-prepare-ready').touch(mode=0o444)


if __name__ == '__main__':
    initialize()
