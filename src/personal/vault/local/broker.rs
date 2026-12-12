//! Relay one request from a VM-specific command gate to an authenticated TLS
//! client inside the vault VM. The Mac carries TLS records and the result body.
use super::*;
use std::os::fd::OwnedFd;
use std::os::unix::{fs::DirBuilderExt, net::UnixListener};
use std::process::{Child, Command, Stdio};

const LIMIT: usize = 4 * 1024 * 1024;
const FAILED: &str = "The vault could not complete the approved read.";

struct SocketDir(PathBuf);
impl Drop for SocketDir {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("stream"));
        let _ = fs::remove_dir(&self.0);
    }
}

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn get(
    s: &Session,
    index: usize,
    expires: i64,
    path: &str,
    sid: &str,
    live: impl Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    let route = s.policy.outbound.as_ref().ok_or(UNAVAILABLE)?;
    let tool = route.tools.get(index).ok_or(UNAVAILABLE)?;
    let b = tool.brokered.as_ref().ok_or(UNAVAILABLE)?;
    let dest = route.resolve_resource(&b.delivery.resource)?;
    if !eligible(s) || !route.local_resource(dest) || !crate::sandbox::tool::broker_path(path) {
        return Err(UNAVAILABLE.into());
    }
    let host = tool.connect.first().ok_or(UNAVAILABLE)?;
    let key = scope(s);
    let r = read(&location(&key), now())
        .filter(|r| r.sid == sid)
        .ok_or(UNAVAILABLE)?;
    let source = Guest {
        name: NAME.into(),
        sid: r.sid,
        identity: r.identity,
    };
    let expires = expires.min(r.until);
    let check = || -> Result<()> {
        live()?;
        if expires <= now() || activation(s).as_deref() != Some(sid) {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    };
    check()?;
    let uid = source.run("id -u", 6)?.parse::<u32>().map_err(|_| FAILED)?;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FAILED)?;
    let nonce = crate::personal::hex(&bytes);
    let dir = PathBuf::from(format!("/private/tmp/dvm-b-{nonce}"));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|_| FAILED)?;
    let dir = SocketDir(dir);
    let file = dir.0.join("stream");
    let listener = UnixListener::bind(&file).map_err(|_| FAILED)?;
    listener.set_nonblocking(true).map_err(|_| FAILED)?;
    let remote = format!("/run/user/{uid}/deskvm-{sid}");
    let request = json!({"scope":key,"index":index,"alias":dest.rsplit('/').next().ok_or(FAILED)?,
        "expires":expires,"read":path,"nonce":nonce});
    check()?;
    // Never share this forwarding socket with another operation, even on the same VM.
    let mut ssh = Guard(Command::new("ssh")
        .args(["-o","ControlMaster=no","-o","ControlPath=none","-o","ControlPersist=no",
               "-o","ExitOnForwardFailure=yes","-T","-R"])
        .arg(format!("{remote}/{nonce}:{}",file.display()))
        .args(ops::ssh_args(&source.config()?))
        .arg(format!("cd {remote} && test -S issuer.sock && test ! -f cancel && /usr/bin/python3 -I issuer.py"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|_|FAILED)?);
    writeln!(ssh.0.stdin.take().ok_or(FAILED)?, "{request}").map_err(|_| FAILED)?;
    let mut out = ssh.0.stdout.take().ok_or(FAILED)?.take(LIMIT as u64 + 6);
    let reader = std::thread::spawn(move || {
        let mut data = Vec::new();
        out.read_to_end(&mut data).map(|_| data)
    });
    let mut transport = None;
    let start = Instant::now();
    loop {
        check()?;
        if start.elapsed() > Duration::from_secs(35) {
            return Err(FAILED.into());
        }
        if let Some(exit) = ssh.0.try_wait().map_err(|_| FAILED)? {
            if !exit.success() || transport.is_none() {
                return Err(FAILED.into());
            }
            break;
        }
        if transport.is_none() {
            match listener.accept() {
                Ok((socket, _)) => {
                    check()?;
                    let input = OwnedFd::from(socket.try_clone().map_err(|_| FAILED)?);
                    transport = Some(Guard(
                        Command::new(crate::net_helper_path().ok_or(FAILED)?)
                            .args(["workspace-connect", host, &route.transport()?])
                            .stdin(input)
                            .stdout(OwnedFd::from(socket))
                            .stderr(Stdio::null())
                            .spawn()
                            .map_err(|_| FAILED)?,
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
                Err(_) => return Err(FAILED.into()),
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let data = reader.join().map_err(|_| FAILED)?.map_err(|_| FAILED)?;
    check()?;
    if !(5..=LIMIT + 5).contains(&data.len())
        || data[0] != b'B'
        || u32::from_be_bytes(data[1..5].try_into().unwrap()) as usize != data.len() - 5
    {
        return Err(FAILED.into());
    }
    Ok(data[5..].to_vec())
}
