"""Exercise guest HTTPS through a test CONNECT proxy. Origin responses stay on this Mac."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import datetime
import ipaddress
import json
from pathlib import Path
import socket
from socketserver import StreamRequestHandler, ThreadingTCPServer
import ssl
import subprocess
import sys
import threading
import time

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID

HOST="example.com"


def certificates(root):
    key=rsa.generate_private_key(public_exponent=65537,key_size=2048)
    name=x509.Name([x509.NameAttribute(NameOID.COMMON_NAME,"DeskVM isolated QA CA")])
    now=datetime.datetime.now(datetime.timezone.utc)
    def base(subject,issuer,key):
        return (x509.CertificateBuilder().subject_name(subject).issuer_name(issuer)
                .public_key(key.public_key()).serial_number(x509.random_serial_number())
                .not_valid_before(now-datetime.timedelta(minutes=1)).not_valid_after(now+datetime.timedelta(days=1)))
    # The guest uses Python 3.13's strict certificate checks as well as Node's.
    issuer = x509.AuthorityKeyIdentifier.from_issuer_public_key(key.public_key())
    ca = (base(name, name, key)
          .add_extension(x509.BasicConstraints(ca=True, path_length=0), True)
          .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), False)
          .add_extension(x509.KeyUsage(digital_signature=True, content_commitment=False,
                                       key_encipherment=False, data_encipherment=False,
                                       key_agreement=False, key_cert_sign=True, crl_sign=True,
                                       encipher_only=False, decipher_only=False), True)
          .sign(key, hashes.SHA256()))
    leaf=rsa.generate_private_key(public_exponent=65537,key_size=2048)
    subject=x509.Name([x509.NameAttribute(NameOID.COMMON_NAME,HOST)])
    cert = (base(subject, name, leaf)
            .add_extension(issuer, False)
            .add_extension(x509.SubjectAlternativeName([x509.DNSName(HOST), x509.DNSName("example.org")]), False)
            .sign(key, hashes.SHA256()))
    certfile=root/"server.pem";keyfile=root/"server-key.pem"
    certfile.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    keyfile.write_bytes(leaf.private_bytes(serialization.Encoding.PEM,serialization.PrivateFormat.PKCS8,serialization.NoEncryption()))
    ctx=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(certfile,keyfile)
    return ctx,ca.public_bytes(serialization.Encoding.PEM).decode()


@contextmanager
def proxy(root, resource=None, handler=None):
    ctx,pem=certificates(root)
    requested=[];slow=threading.Event();closed=threading.Event()
    class Handler(StreamRequestHandler):
        def handle(self):
            first=self.rfile.readline(1024).decode().split()
            if len(first)!=3:return
            method,authority,_=first
            address,port=authority.rsplit(":",1)
            assert method=="CONNECT" and port=="443" and ipaddress.ip_address(address.strip("[]")).is_global
            while self.rfile.readline(4096) not in (b"\r\n",b""): pass
            self.wfile.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
            try:
                with ctx.wrap_socket(self.connection,server_side=True) as tls:
                    tls.settimeout(12)
                    req=b""
                    while b"\r\n\r\n" not in req:
                        chunk=tls.recv(2048)
                        if not chunk:return
                        req+=chunk
                    request=req.decode()
                    verb,path,_=request.splitlines()[0].split()
                    if handler:
                        assert verb == "GET"
                        headers = {k.lower():v.strip() for k, v in (row.split(":", 1) for row in request.split("\r\n\r\n")[0].splitlines()[1:])}
                        requested.append(path)
                        body = handler(headers["host"], path, headers)
                        tls.sendall(f"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {len(body)}\r\n\r\n".encode()+body)
                        return
                    assert verb=="GET" and f"Host: {HOST}\r\n" in request
                    requested.append(path)
                    if path=="/slow":
                        slow.set()
                        if tls.recv(1)==b"":closed.set()
                        return
                    if resource is not None:
                        body = resource(path)
                        tls.sendall(f"HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\n\r\n".encode()+body)
                        return
                    if path=="/redirect":
                        tls.sendall(b"HTTP/1.1 302 Found\r\nLocation: https://localhost/\r\nContent-Length: 0\r\n\r\n")
                    else:
                        tls.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 14\r\n\r\napproved bytes")
            except (ssl.SSLError,OSError):
                if slow.is_set():closed.set()
    class Server(ThreadingTCPServer):
        daemon_threads=True
    with Server(("127.0.0.1",0),Handler) as srv:
        thread=threading.Thread(target=srv.serve_forever,daemon=True);thread.start()
        try:yield srv.server_address[1],pem,requested,slow,closed
        finally:srv.shutdown();thread.join()


def check(lib):
    with proxy(lib.root) as (port,pem,seen,slow,closed):
        settings=lib.root/"policy.json"
        settings.write_text(json.dumps({"outbound":{"hosts":[HOST],"proxy":f"127.0.0.1:{port}","trusted_ca":pem}}))
        key=lib.root/"outbound.key"
        pairing=lib.cli("workspace","pair","Dependency reader","pkg",key,"-",settings)
        pairing.check_returncode()
        assert json.loads(pairing.stdout)["available_profiles"] == ["offline","approved_https"]
        req=dict(request_id="start",conversation="chat",project="pkg",profile="approved_https",ttl_seconds=180)
        def ready(s):
            ids={k:s[k] for k in ("session","run")}
            until=time.monotonic()+60
            while s["phase"] in ("queued", "preparing") and time.monotonic()<until:
                time.sleep(.1)
                s=lib.rpc(key,"reconnect",**ids)["workspace"]
            assert s["phase"]=="ready",s
            return s,ids
        s,ids=ready(lib.rpc(key,"acquire",**req))
        assert "proxy" not in json.dumps(s["policy"]) and "CERTIFICATE" not in json.dumps(s)
        assert s["policy"]["https_destinations"] == [HOST]
        def command(op,script,grant=None,**kwargs):
            return lib.rpc(key,"exec",**ids,operation=op,version=s["version"],timeout=20,
                           argv=["sh","-c",script],network_grant=grant,**kwargs)
        def request(r,op,host=HOST,seconds=30,**kwargs):
            return lib.rpc(key,"request_network",**ids,version=s["version"],request_id=r,operation=op,
                           host=host,seconds=seconds,**kwargs)
        def decide(r,decision):
            return lib.rpc(None,"network_decision",session=s["session"],version=s["version"],request=r,decision=decision)
        def read(path):return f"deskvm-get https://{HOST}/{path}"
        assert command("direct","deskvm-get https://example.com/")["exit_code"]!=0
        assert "outside" in request("outside","read","localhost",denied=True)
        first=request("a","read-package-index")
        assert first["state"]=="requested" and request("a","read-package-index")==first
        lib.snapshot()
        assert decide("a","deny")["state"]=="denied"
        assert "grant" in command("read-package-index",read("pkg"),"a",denied=True)
        assert seen==[]
        assert request("b","get")["state"]=="requested"
        assert decide("b","allow")["state"]=="approved"
        assert "grant" in command("wrong-operation",read("pkg"),"b",denied=True)
        # A child starts under the same profile but has its own grant registry.
        child,cids=ready(lib.rpc(key,"acquire",**dict(req,request_id="fork",conversation="copy",
            from_baseline_of={**ids,"version":s["version"]})))
        assert child["network"] is None
        assert "grant" in lib.rpc(key,"exec",**cids,operation="get",version=1,timeout=5,
                                  argv=["true"],network_grant="b",denied=True)
        result=command("get",read("pkg")+"; "+read("pkg"),"b")
        assert result["stdout"]=="approved bytes" and result["exit_code"]!=0,result
        assert seen==["/pkg"],seen
        assert command("get",read("pkg")+"; "+read("pkg"),"b")==result and seen==["/pkg"]
        request("c","redirect");decide("c","allow")
        assert "302" in command("redirect",read("redirect"),"c")["stderr"]
        assert seen==["/pkg","/redirect"]
        request("d","slow");decide("d","allow")
        with ThreadPoolExecutor(1) as pool:
            pending=pool.submit(command,"slow",read("slow"),"d")
            assert slow.wait(10)
            assert decide("d","revoke")["state"] in {"revoking","revoked"}
            assert pending.result(timeout=8)["exit_code"]!=0
            assert closed.wait(3),"the proxy still has an active upstream connection"
        assert lib.rpc(key,"reconnect",**ids)["workspace"]["network"]["state"]=="revoked"
        request("e","expired",seconds=2);decide("e","allow");time.sleep(2.1)
        assert "grant" in command("expired",read("late"),"e",denied=True)
        assert request("e","expired",seconds=2)["state"]=="expired"
        assert seen==["/pkg","/redirect","/slow"]
        slow.clear();closed.clear()
        request("f","expiry-in-use",seconds=4);decide("f","allow")
        with ThreadPoolExecutor(1) as pool:
            pending=pool.submit(command,"expiry-in-use",read("slow"),"f")
            assert slow.wait(3)
            assert pending.result(timeout=8)["exit_code"]!=0
            assert closed.wait(3),"grant expired with an open upstream connection"
        assert lib.rpc(key,"reconnect",**ids)["workspace"]["network"]["state"]=="expired"
        sdk = Path(__file__).resolve().parents[1] / "integrations/langchain/check_backend.py"
        subprocess.run([lib.args.deepagents_python or sys.executable,sdk,lib.binary,key,"pkg",
                        "--network-session","chat",ids["session"],ids["run"]],env=lib.env,check=True)
        assert seen==["/pkg","/redirect","/slow","/slow","/model"],seen
        slow.clear();closed.clear()
        request("g","interrupted");decide("g","allow")
        with ThreadPoolExecutor(1) as pool:
            interrupted=dict(action="exec",**ids,operation="interrupted",version=s["version"],timeout=20,
                             argv=["/usr/local/bin/deskvm-get","https://example.com/slow"],network_grant="g")
            job=pool.submit(lib.cli,"workspace","call",key,data=interrupted)
            assert slow.wait(10)
            lib.stop(crash=True)
            assert job.result(timeout=10).returncode!=0
            assert closed.wait(5),"owner exited with an open upstream connection"
        lib.start()
        assert lib.rpc(key,"reconnect",**ids)["workspace"]["phase"]=="lost"
        assert lib.rpc(key,**interrupted)["outcome"]=="unknown"
        for item in (cids,ids):
            state=lib.rpc(key,"reconnect",**item)["workspace"]
            lib.rpc(None,"end",session=item["session"],version=state["version"])
        print("PASS: guest HTTPS over pinned CONNECT, denial, replay, fork isolation, redirects, live revoke/expiry, and owner crash during transfer.",flush=True)
