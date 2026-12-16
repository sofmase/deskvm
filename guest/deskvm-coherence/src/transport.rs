//! Connection to the host: vsock (CID 2, port 7100) by default, or TCP for tests.
//! A connection thread connects (retrying every 2 s), sends Hello, reads host messages and
//! hands them to the main loop. A writer thread per connection writes outgoing messages and
//! reports when a Frame has been fully written (the main loop then sends that window's next
//! Frame: back-pressure, so a slow host never builds a queue of stale frames).

use std::fs::File;
use std::io::{BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::mpsc;
use std::time::Duration;

use crate::proto::{self, HostMsg};
use crate::Ev;

type LoopSender = mpsc::Sender<Ev>;

#[derive(Clone, Debug)]
pub enum Target {
    Vsock { cid: u32, port: u32 },
    Tcp(String),
}

/// One outgoing message. `frame_of` is set for Frames: the window id to report once written.
pub struct Out {
    pub bytes: Vec<u8>,
    pub frame_of: Option<u32>,
}

pub enum Event {
    Connected { gen: u64, tx: mpsc::Sender<Out> },
    Disconnected { gen: u64 },
    Msg { gen:u64, msg:HostMsg },
    FrameWritten { gen: u64, id: u32 },
}

/// `caps`: the Hello capability word (proto::CAN_*).
pub fn spawn(target: Target, events: LoopSender, caps: u32) {
    std::thread::Builder::new()
        .name("host-conn".into())
        .spawn(move || conn_loop(target, events, caps))
        .expect("spawn connection thread");
}

fn connect(target: &Target) -> std::io::Result<OwnedFd> {
    match target {
        Target::Tcp(addr) => {
            let s = std::net::TcpStream::connect(addr)?;
            s.set_nodelay(true)?;
            Ok(OwnedFd::from(s))
        }
        Target::Vsock { cid, port } => unsafe {
            let fd = libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let owned = OwnedFd::from_raw_fd(fd);
            let mut addr: libc::sockaddr_vm = std::mem::zeroed();
            addr.svm_family = libc::AF_VSOCK as libc::sa_family_t;
            addr.svm_cid = *cid;
            addr.svm_port = *port;
            let r = libc::connect(
                fd,
                &addr as *const libc::sockaddr_vm as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_vm>() as libc::socklen_t,
            );
            if r < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(owned)
        },
    }
}

fn shutdown(fd: RawFd) {
    unsafe {
        libc::shutdown(fd, libc::SHUT_RDWR);
    }
}

fn conn_loop(target: Target, events: LoopSender, caps: u32) {
    let mut gen = 0u64;
    let mut last_err = String::new();
    loop {
        let fd = match connect(&target) {
            Ok(fd) => fd,
            Err(e) => {
                let msg = e.to_string();
                if msg != last_err {
                    eprintln!("deskvm-coherence: connect {target:?}: {msg} (retrying every 2 s)");
                    last_err = msg;
                }
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        last_err.clear();
        gen += 1;
        eprintln!("deskvm-coherence: connected to host {target:?}");
        let raw = fd.as_raw_fd();
        let file = File::from(fd);
        let mut wfile = match file.try_clone() {
            Ok(f) => f,
            Err(e) => {
                eprintln!("deskvm-coherence: dup socket: {e}");
                continue;
            }
        };
        if let Err(e) = wfile.write_all(&proto::hello(caps)) {
            eprintln!("deskvm-coherence: send Hello: {e}");
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        let (tx, rx) = mpsc::channel::<Out>();
        let wevents = events.clone();
        let wgen = gen;
        std::thread::Builder::new()
            .name("host-writer".into())
            .spawn(move || {
                for out in rx {
                    if let Err(e) = wfile.write_all(&out.bytes) {
                        eprintln!("deskvm-coherence: write to host: {e}");
                        shutdown(wfile.as_raw_fd());
                        break;
                    }
                    if let Some(id) = out.frame_of {
                        if wevents.send(Ev::Host(Event::FrameWritten { gen: wgen, id })).is_err() {
                            break;
                        }
                    }
                }
            })
            .expect("spawn writer thread");
        if events.send(Ev::Host(Event::Connected { gen, tx })).is_err() {
            return;
        }
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        loop {
            match proto::read_msg(&mut reader) {
                Ok(m) => {
                    if events.send(Ev::Host(Event::Msg { gen, msg:m })).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    eprintln!("deskvm-coherence: host connection closed: {e}");
                    break;
                }
            }
        }
        shutdown(raw);
        if events.send(Ev::Host(Event::Disconnected { gen })).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
