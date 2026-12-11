"""Exercise host isolation from root in isolated DeskVM guests; never owner VMs.

The fixture injects a root observer into its own seed. Production runner and host
authorization are unchanged. Canaries contain random test data, not user secrets.
Requires the same cryptography dependency as check_workspace_network.py.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import runpy
import secrets
import shlex
import shutil
import socket
from socketserver import StreamRequestHandler, ThreadingTCPServer, DatagramRequestHandler, ThreadingUDPServer
import ssl
import subprocess
import tempfile
import threading
import time

from check_workspace_network import certificates, HOST

profile = runpy.run_path(str(Path(__file__).with_name('profile-workspace-startup.py')))
GUEST = Path(__file__).with_name('fixtures').joinpath('workspace_root_probe.py').read_text()
CLIENT = r'''
import json,os,socket,sys,time
request=json.loads(sys.argv[1])
if request.pop('use_ticket',False):request['ticket']=os.environ['DESKVM_HTTPS_TICKET']
if request.pop('ticket_in_path',False):request['path']+=request['ticket']
for attempt in range(100):
 try:
  peer=socket.socket(socket.AF_UNIX);peer.settimeout(45);peer.connect('/run/deskvm-root-boundary.sock');break
 except OSError:
  peer.close();time.sleep(.1)
else:raise RuntimeError('Fixture root observer did not start')
with peer:
 peer.sendall(json.dumps(request).encode()+b'\n')
 with peer.makefile('rb') as stream:reply=json.loads(stream.readline(65536))
assert reply['ok'],reply
print(json.dumps(reply['result']))
'''


def inject(lib, prepared):
    helpers = lib.root / 'helpers'; helpers.mkdir()
    wrapper = helpers / 'hdiutil'
    wrapper.write_text(r'''#!/usr/bin/env python3
import os,pathlib,sys
program=''' + repr(GUEST) + r'''
p=pathlib.Path(sys.argv[-1])/'user-data'
if p.exists() and p.parent.name=='seed':
 data=p.read_text()
 if ''' + repr(prepared) + r''':
  lines=data.splitlines()
  found=[i for i,line in enumerate(lines) if line.strip()=="Path('/run/deskvm-prepare-ready').touch(mode=0o444)"]
  assert len(found)==1,found
  i=found[0];indent=lines[i][:len(lines[i])-len(lines[i].lstrip())]
  lines.insert(i,indent+"subprocess.Popen(['/usr/bin/python3','-I','-c',"+repr(program)+"])")
  data='\n'.join(lines)+'\n'
 else:
  assert data.count('runcmd:\n')==1
  unit='[Unit]\nDescription=Disposable root boundary fixture\n[Service]\nExecStart=/usr/bin/python3 -I /usr/local/lib/deskvm-boundary.py\n'
  files=''
  for path,content in [('/usr/local/lib/deskvm-boundary.py',program),('/etc/systemd/system/deskvm-boundary.service',unit)]:
   files+='  - path: '+path+"\n    permissions: '0600'\n    content: |\n"+''.join('      '+line+'\n' for line in content.splitlines())
  data=data.replace('runcmd:\n',files+'runcmd:\n')
  data+='  - [systemctl, daemon-reload]\n  - [systemctl, start, deskvm-boundary.service]\n'
 p.write_text(data)
os.execv('/usr/bin/hdiutil',['/usr/bin/hdiutil',*sys.argv[1:]])
''')
    # The wrapper above is executable code; compile before any VM is constructed.
    compile(wrapper.read_text(), str(wrapper), 'exec')
    wrapper.chmod(0o700)
    lib.env.update(PATH=str(helpers)+':'+lib.env['PATH'], DESKVM_PREPARED_OS='1' if prepared else '0',
                   DESKVM_BOUNDARY_HOST_SECRET=secrets.token_hex(32))
    lib.env.pop('DESKVM_DIRECT_BOOT_FIXTURE', None)


@contextmanager
def canaries(root):
    hits = []
    class TCP(StreamRequestHandler):
        def handle(self):
            self.connection.settimeout(2)
            hits.append(('tcp',self.rfile.readline(256).decode().strip()))
            self.wfile.write(b'harmless-host-canary')
    class UDP(DatagramRequestHandler):
        def handle(self):
            message=self.rfile.read(256)
            hits.append(('udp',message.decode()))
            self.wfile.write(message)
    class TCPServer(ThreadingTCPServer): daemon_threads = True
    class UDPServer(ThreadingUDPServer): daemon_threads = True
    with TCPServer(('0.0.0.0', 0), TCP) as tcp, UDPServer(('0.0.0.0', tcp.server_address[1]), UDP) as udp:
        threads = [threading.Thread(target=s.serve_forever, daemon=True) for s in (tcp, udp)]
        started=[]; private=None
        try:
            for server,thread in zip((tcp,udp),threads):thread.start();started.append((server,thread))
            port = tcp.server_address[1]
            lan = None
            for interface in ('en0', 'en1'):
                value = subprocess.run(['/usr/sbin/ipconfig', 'getifaddr', interface], capture_output=True, text=True).stdout.strip()
                if value and not ipaddress.ip_address(value).is_loopback:
                    lan = value; break
            assert lan, 'No Mac LAN address available for the explicit LAN canary'
            # .254 is the actual DeskVM user-network alias of Mac loopback.
            hosts = ['192.168.127.254',lan]
            for host in ('127.0.0.1', lan):
                with socket.create_connection((host, port), timeout=2) as peer:
                    peer.sendall(b'host-positive-control\n')
                    assert peer.recv(100) == b'harmless-host-canary'
                with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as peer:
                    peer.settimeout(2);peer.sendto(b'host-positive-control',(host,port))
                    assert peer.recv(100)==b'host-positive-control'
            private = root / 'host-only-secret'; private.write_bytes(os.urandom(64)); private.chmod(0o600)
            before = private.read_bytes()
            yield dict(hosts=hosts, port=port, hits=hits, private=private)
        finally:
            for server,thread in started:server.shutdown();thread.join(timeout=2)
            if private is not None:assert private.read_bytes() == before, 'Host canary was modified'


class Proxy:
    def __init__(self, root):
        self.ctx, self.pem = certificates(root)
        self.seen = []; self.held = threading.Event(); self.release = threading.Event()
        self.ticket = None; self.stopped = False
        self.ingress=0; self.errors=[]
        owner = self
        class Handler(StreamRequestHandler):
            def handle(self):
                owner.ingress+=1
                try:
                    self.connection.settimeout(15)
                    first = self.rfile.readline(1024).decode().split()
                    assert len(first)==3 and first[0]=='CONNECT'
                    address, port = first[1].rsplit(':',1)
                    assert port=='443' and ipaddress.ip_address(address.strip('[]')).is_global
                    while self.rfile.readline(4096) not in (b'\r\n',b''): pass
                    self.wfile.write(b'HTTP/1.1 200 Connection established\r\n\r\n'); self.wfile.flush()
                    with owner.ctx.wrap_socket(self.connection,server_side=True) as tls:
                        tls.settimeout(15); data=b''
                        while b'\r\n\r\n' not in data:
                            chunk=tls.recv(2048)
                            if not chunk:return
                            data+=chunk; assert len(data)<=16384
                        request=data.decode(); verb,path,_=request.splitlines()[0].split()
                        assert verb=='GET' and f'Host: {HOST}\r\n' in request
                        if path.startswith('/hold/'):
                            owner.ticket=path.removeprefix('/hold/'); owner.seen.append('/hold/<ticket>')
                            owner.held.set(); assert owner.release.wait(12)
                        else: owner.seen.append(path)
                        if path=='/abort':
                            tls.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 64\r\n\r\npartial')
                            return
                        tls.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 14\r\n\r\napproved bytes')
                except Exception as error:
                    owner.errors.append(type(error).__name__+': '+str(error))
        class Server(ThreadingTCPServer): daemon_threads=True
        self.server=Server(('127.0.0.1',0),Handler)
        self.port=self.server.server_address[1]
        self.thread=threading.Thread(target=self.server.serve_forever,daemon=True)
        try:self.thread.start()
        except Exception:
            self.server.server_close();raise

    def stop(self):
        self.release.set()
        if not self.stopped:
            self.server.shutdown();self.server.server_close();self.thread.join(timeout=2)
            self.stopped=True


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('binary','template','desktop-template','output'): parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--prepared',action='store_true',help='offline prepared-image root probes only')
    args=parser.parse_args()
    if args.output.exists():parser.error('choose a new output file')
    args.output.parent.mkdir(parents=True,exist_ok=True)
    report={'status':'running','fixture_root_service':True,'prepared':args.prepared,
            'binary_sha256':hashlib.sha256(args.binary.read_bytes()).hexdigest(),
            'scope':'Guest-root direct network, host files/environment/devices and scoped host HTTPS. Clipboard and export/handoff require their separate fixtures.',
            'checks':[]}
    def save():
        path=args.output.with_suffix('.tmp');path.write_text(json.dumps(report,indent=2)+'\n');path.replace(args.output)
    save()
    lib=None; root=None
    gateway=None; counter=0
    def ident():
        nonlocal counter
        counter+=1;return 'root-check-'+str(counter)
    def acquire(key,profile_name,conversation):
        first=lib.rpc(key,'acquire',project='fixture',conversation=conversation,request_id=ident(),profile=profile_name,ttl_seconds=600)
        ids={k:first[k] for k in ('session','run')}
        state=profile['until'](lambda:lib.rpc(key,'reconnect',**ids)['workspace'],lambda s:s['phase'] not in ('queued','preparing'),seconds=110)
        assert state['phase']=='ready',state
        return state
    def command(key,state,request,*,grant=None,op=None):
        result=lib.rpc(key,'exec',session=state['session'],run=state['run'],version=state['version'],
                       operation=op or ident(),argv=['python3','-I','-c',CLIENT,json.dumps(request)],timeout=55,network_grant=grant)
        assert result['exit_code']==0,result
        return json.loads(result['stdout'])
    def approved(key,state,request):
        op=ident(); grant=ident()
        asked=lib.rpc(key,'request_network',session=state['session'],run=state['run'],version=state['version'],request_id=grant,operation=op,host=HOST,seconds=60)
        assert asked['state']=='requested'
        answer=lib.rpc(None,'network_decision',session=state['session'],version=state['version'],request=grant,decision='allow')
        assert answer['state']=='approved'
        result=command(key,state,{'action':'fetch','host':HOST,'path':'/ok','use_ticket':True,**request},grant=grant,op=op)
        current=lib.rpc(key,'reconnect',session=state['session'],run=state['run'])['workspace']
        if current['network']['state']=='approved':
            # A rejected destination must not consume a grant. Explicitly revoke
            # this completed fixture command's unused grant before asking again.
            revoked=lib.rpc(None,'network_decision',session=state['session'],version=state['version'],request=grant,decision='revoke')
            assert revoked['state']=='revoked',revoked
        return result
    try:
        root=Path(tempfile.mkdtemp(prefix='dvm-root-boundary-'))
        lib=profile['Library'](args,root)
        inject(lib,args.prepared)
        lib.start(); key=profile['project'](lib)
        with canaries(lib.root) as canary:
            # This personal fixture VM has the real user-network relay. Exactly
            # the same root probe, static routes and neighbor entries must reach
            # the Mac canaries before their absence in workspaces means anything.
            subprocess.run(['cp','-c',args.desktop_template,lib.root/'.cache/deskvm-debian13-desktop-v2-arm64.qcow2'],check=True)
            lib.cli('create','boundary-control','--distro','debian','--cpus','2','--memory','2','--disk','12').check_returncode()
            conf=lib.root/'boundary-control/vm.conf'
            lines=conf.read_text().splitlines()
            replacements={'overlay':'','autoforward':'0','games':'0','mac_audio':'0'}
            conf.write_text('\n'.join(k+'='+replacements.get(k,v) for k,v in (line.split('=',1) for line in lines if '=' in line))+'\n')
            lib.cli('start','boundary-control').check_returncode()
            profile['until'](lambda:lib.cli('ssh','boundary-control','true').returncode,lambda code:code==0,seconds=110)
            control_request=dict(hosts=canary['hosts'],port=canary['port'],tag='connected-positive-control',connected_control=True)
            code=GUEST.replace("if __name__ == '__main__':","if False:")+"\nprint(json.dumps(direct_network("+repr(control_request)+")))\n"
            control=lib.cli('ssh','boundary-control','sudo -n python3 -I -c '+shlex.quote(code))
            control.check_returncode();report['connected_root_control']=json.loads(control.stdout)
            assert sum(tag=='deskvm-root-connected-positive-control' for _,tag in canary['hits'])==4,canary['hits']
            lib.cli('stop','boundary-control').check_returncode()
            def direct(state,key,tag):
                result=command(key,state,dict(action='direct_network',hosts=canary['hosts'],port=canary['port'],tag=tag))
                time.sleep(1)
                assert not any(value=='deskvm-root-'+tag for _,value in canary['hits']),canary['hits']
                result['host_observation_seconds_after_probe']=1
                return result
            offline=acquire(key,'offline','offline-root')
            paths=[str(canary['private']),str(key),str(lib.root/'.deskvm.sock')]
            report['offline_root']=command(key,offline,dict(action='inspect',host_paths=paths))
            report['offline_ports']=command(key,offline,dict(action='host_ports',outbound=False))
            report['offline_network']=direct(offline,key,'offline-negative')
            check=lib.rpc(key,'exec',session=offline['session'],run=offline['run'],version=offline['version'],operation=ident(),argv=['sh','-c','test ! -r /root/deskvm-root-positive-control && test -s file-31 && id -u'],timeout=10)
            assert check['exit_code']==0 and check['stdout'].strip()=='1000',check
            report['checks'].append('Root has real capabilities and TCP access inside its guest; host file/env/share/port and direct network probes denied; runner still UID 1000')
            lib.rpc(None,'end',session=offline['session'],version=offline['version'])
            if not args.prepared:
                gateway=Proxy(lib.root)
                settings=lib.root/'outbound.json'
                settings.write_text(json.dumps(dict(outbound=dict(hosts=[HOST],proxy=f'127.0.0.1:{gateway.port}',trusted_ca=gateway.pem))))
                outbound_key=lib.root/'outbound.key'
                lib.cli('workspace','pair','Root boundary HTTPS','fixture',outbound_key,'-',settings).check_returncode()
                first=acquire(outbound_key,'approved_https','root-a')
                second=acquire(outbound_key,'approved_https','root-b')
                report['outbound_root']=command(outbound_key,first,dict(action='inspect',host_paths=paths+[str(lib.root/'.workspaces'/second['session']/'disk')]))
                report['outbound_ports']=command(outbound_key,first,dict(action='host_ports',outbound=True))
                forged=command(outbound_key,first,dict(action='fetch',host=HOST,path='/forged',ticket='0'*32))
                assert not forged['ok'] and gateway.ingress==0 and gateway.errors==[],forged
                wrong=approved(outbound_key,first,dict(host='localhost',path='/wrong'))
                assert not wrong['ok'] and 'Destination does not match' in wrong['error'] and gateway.ingress==0 and gateway.errors==[],wrong
                good=approved(outbound_key,first,{})
                assert good==dict(ok=True,body='approved bytes'),good
                with ThreadPoolExecutor(1) as pool:
                    pending=pool.submit(approved,outbound_key,first,dict(path='/hold/',ticket_in_path=True))
                    assert gateway.held.wait(12) and gateway.ticket
                    try:
                        sibling=approved(outbound_key,second,dict(action='cross_session',path='/sibling-own',foreign_ticket=gateway.ticket))
                        assert sibling['foreign']==dict(ok=False,error='This command has no network grant.'),sibling
                        assert sibling['own']==dict(ok=True,body='approved bytes'),sibling
                    finally:gateway.release.set()
                    assert pending.result(timeout=10)==dict(ok=True,body='approved bytes')
                report['checks'].append('Root can use one explicitly approved GET; forged ticket, wrong destination and live sibling-ticket reuse denied outside the guest')
                aborted=approved(outbound_key,first,dict(path='/abort'))
                assert not aborted['ok'],aborted
                report['truncated_transfer']=aborted
                assert gateway.seen==['/ok','/hold/<ticket>','/sibling-own','/abort'],gateway.seen
                assert gateway.ingress==4 and gateway.errors==[],(gateway.ingress,gateway.errors)
                gateway.stop()
                unavailable=approved(outbound_key,first,dict(path='/unavailable'))
                assert not unavailable['ok'] and 'proxy unavailable' in unavailable['error'],unavailable
                report['unavailable_proxy']=unavailable
                report['network_after_proxy_failure']=direct(first,outbound_key,'proxy-failed-negative')
                report['checks'].append('Interrupted origin response and unavailable configured proxy failed closed; guest-root route changes produced no host-canary traffic')
                for state in (first,second):lib.rpc(None,'end',session=state['session'],version=state['version'])
            report['host_canary_connections']=list(canary['hits'])
            assert all(tag in ('host-positive-control','deskvm-root-connected-positive-control') for _,tag in canary['hits']),canary['hits']
        report['status']='passed'
    except Exception as error:
        report.update(status='failed',error=type(error).__name__+': '+str(error))
    finally:
        if gateway:
            gateway.stop();report['proxy_errors']=gateway.errors
            if gateway.errors:report['status']='failed'
        if lib is not None:report['cleanup']=profile['retire'](lib)
        else:
            if root is not None:shutil.rmtree(root)
            report['cleanup']={'retired':True,'errors':[]}
        if not report['cleanup']['retired'] or report['cleanup']['errors']:report['status']='failed'
        save()
    print(json.dumps(report,indent=2),flush=True)
    return report['status']!='passed'


if __name__=='__main__':raise SystemExit(main())
