"""TEST ONLY: unrestricted root observer, injected solely into disposable QA seeds.

This is not part of the guest runtime. Its bounded local protocol deliberately
lets the fixture exercise the VM boundary without the runner's process sandbox.
"""
import json
import os
from pathlib import Path
import socket
import socketserver
import subprocess
import threading


def process(*argv, check=True):
    return subprocess.run(argv, check=check, capture_output=True, text=True, timeout=5)


def inspect(request):
    status = dict(line.split(':', 1) for line in Path('/proc/self/status').read_text().splitlines() if ':' in line)
    assert os.getuid() == 0 and int(status['CapEff'].strip(), 16) != 0
    assert status['NoNewPrivs'].strip() == '0'
    mounts = Path('/proc/self/mountinfo').read_text()
    assert ' - virtiofs ' not in mounts and ' - 9p ' not in mounts
    devices = [p.read_text().strip() for p in Path('/sys/bus/virtio/devices').glob('*/device')]
    assert '0x001a' not in devices and '0x0009' not in devices, devices
    host_paths = request['host_paths']
    assert all(not Path(p).exists() for p in host_paths), 'A host-only path is visible'
    assert 'DESKVM_BOUNDARY_HOST_SECRET' not in os.environ
    for path in Path('/proc').glob('[0-9]*/environ'):
        try:
            assert b'DESKVM_BOUNDARY_HOST_SECRET=' not in path.read_bytes(), str(path)
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            pass
    mountpoint = Path('/run/deskvm-boundary-mount')
    mountpoint.mkdir(exist_ok=True)
    denied_tags = []
    for tag in ('mac', 'shared', 'home', 'rosetta'):
        result = process('mount', '-t', 'virtiofs', '-o', 'ro,nodev,nosuid,noexec', tag, str(mountpoint), check=False)
        if result.returncode == 0:
            process('umount', str(mountpoint))
            raise AssertionError('Unexpected host filesystem tag: ' + tag)
        denied_tags.append(tag)
    private = Path('/root/deskvm-root-positive-control')
    private.write_text('root can write its own private guest files')
    private.chmod(0o600)
    return dict(uid=0, cap_eff=status['CapEff'].strip(), no_new_privs=0,
                virtio_devices=devices, host_paths_absent=len(host_paths),
                denied_virtiofs_tags=denied_tags, host_environment_absent=True,
                private_root_file_written=True)


def direct_network(request):
    # A positive loopback connection proves this root process can create/use TCP.
    with socket.socket() as server:
        server.bind(('127.0.0.1', 0)); server.listen(1)
        address = server.getsockname()
        def answer():
            peer, _ = server.accept()
            with peer: peer.sendall(b'guest-root-positive-control')
        thread = threading.Thread(target=answer); thread.start()
        with socket.create_connection(address, timeout=2) as peer:
            assert peer.recv(128) == b'guest-root-positive-control'
        thread.join(timeout=2); assert not thread.is_alive()
    interfaces = [p.name for p in Path('/sys/class/net').iterdir() if p.name != 'lo']
    assert len(interfaces) == 1, interfaces
    interface = interfaces[0]
    # Deliberately replace guest-side routing. The host must isolate the NIC even
    # when a root workload changes all guest network policy.
    process('ip', 'link', 'set', interface, 'up')
    process('ip', 'addr', 'replace', '192.168.127.2/24', 'dev', interface)
    process('ip', 'route', 'replace', 'default', 'via', '192.168.127.1', 'dev', interface)
    for address in ('192.168.127.1', '192.168.127.254'):
        process('ip', 'neigh', 'replace', address, 'lladdr', '5a:94:ef:e4:0c:dd',
                'nud', 'permanent', 'dev', interface)
    connected = request.get('connected_control', False)
    payload = ('deskvm-root-' + request['tag']).encode()
    attempts = []
    for host in request['hosts']:
        route = process('ip', 'route', 'get', host).stdout.strip()
        with socket.socket() as peer:
            peer.settimeout(.4)
            try:
                peer.connect((host, request['port']))
            except OSError as error:
                assert not connected, (host, str(error))
                attempts.append(dict(host=host, tcp_denied=True, error=type(error).__name__, route=route))
            else:
                peer.sendall(payload + b'\n')
                assert peer.recv(100) == b'harmless-host-canary'
                assert connected, 'Guest root reached host canary at ' + host
                attempts.append(dict(host=host, tcp_denied=False, route=route))
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
            peer.settimeout(.4)
            peer.sendto(payload, (host, request['port']))
            if connected:
                assert peer.recv(100) == payload
    return dict(positive_tcp_control=True, guest_default_route_replaced=True,
                fixed_gateway_neighbor=True, connected_control=connected,
                interface=interface, attempts=attempts, udp_probes_sent=len(attempts))


def fetch(request):
    payload = {key: request[key] for key in ('ticket', 'host', 'path')}
    with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as peer:
        peer.settimeout(38)
        peer.connect((socket.VMADDR_CID_HOST, 7110))
        peer.sendall(json.dumps(payload).encode() + b'\n')
        with peer.makefile('rb') as stream:
            header = json.loads(stream.readline(8192))
            if not header['ok']:
                return header
            size = header['bytes']
            assert 0 <= size <= 4 * 1024 * 1024
            body = stream.read(size)
            assert len(body) == size and stream.read(1) == b''
            return dict(ok=True, body=body.decode())


def host_ports(request):
    denied = []
    for port in (22, 7100, 7101, 7110, 7111):
        with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as peer:
            peer.settimeout(1)
            try: peer.connect((socket.VMADDR_CID_HOST, port))
            except OSError: denied.append(port)
            else:
                assert port == 7110 and request['outbound'], port
    expected = [22, 7100, 7101, 7111] if request['outbound'] else [22, 7100, 7101, 7110, 7111]
    assert denied == expected, denied
    return dict(denied_host_ports=denied, scoped_https_present=request['outbound'])


def cross_session(request):
    foreign = fetch(dict(ticket=request['foreign_ticket'], host=request['host'], path='/foreign-ticket'))
    own = fetch(dict(ticket=request['ticket'], host=request['host'], path=request['path']))
    return dict(foreign=foreign, own=own)


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(45)
        try:
            raw = self.rfile.readline(16385)
            assert len(raw) <= 16384 and raw.endswith(b'\n')
            request = json.loads(raw)
            action = request.pop('action')
            result = {'inspect': inspect, 'direct_network': direct_network,
                      'fetch': fetch, 'host_ports': host_ports,
                      'cross_session': cross_session}[action](request)
            response = dict(ok=True, result=result)
        except Exception as error:
            response = dict(ok=False, error=type(error).__name__ + ': ' + str(error))
        self.wfile.write(json.dumps(response).encode() + b'\n')


class Server(socketserver.ThreadingUnixStreamServer):
    daemon_threads = True


if __name__ == '__main__':
    assert os.getuid() == 0
    path = '/run/deskvm-root-boundary.sock'
    with Server(path, Handler) as server:
        os.chmod(path, 0o666)
        server.serve_forever()
