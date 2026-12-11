//! Private stream inherited by one VM worker. The Linux workspace runner cannot
//! open AF_VSOCK sockets. Only the dedicated graphical service connects here.
use super::*;
use crate::*;
use std::cell::RefCell;
use std::os::fd::FromRawFd;
use std::os::unix::process::CommandExt;

const CHANNEL: &str = "DESKVM_WORKSPACE_WINDOW_FD";

pub(in crate::sandbox::sessions) fn attach(command: &mut Command, child: &UnixStream) {
    let fd = child.as_raw_fd();
    command.env(CHANNEL, fd.to_string());
    // After fork only the child clears close-on-exec on its own copy.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

pub(in crate::sandbox::sessions) fn inherited(browser: bool) -> Result<Option<UnixStream>> {
    if !browser {
        return Ok(None);
    }
    let fd = std::env::var(CHANNEL)
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|fd| *fd >= 3)
        .ok_or("Missing private window channel.")?;
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error().to_string());
    }
    Ok(Some(unsafe { UnixStream::from_raw_fd(fd) }))
}

struct Ivars {
    channel: RefCell<Option<UnixStream>>,
    connection: RefCell<Option<Retained<VZVirtioSocketConnection>>>,
}

fn pump(mut source: UnixStream, mut dest: UnixStream) {
    let _ = io::copy(&mut source, &mut dest);
    let _ = source.shutdown(std::net::Shutdown::Both);
    let _ = dest.shutdown(std::net::Shutdown::Both);
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind=MainThreadOnly]
    #[name = "DeskVMManagedWindowListener"]
    #[ivars=Ivars]
    struct Listener;
    unsafe impl NSObjectProtocol for Listener {}
    unsafe impl VZVirtioSocketListenerDelegate for Listener {
        #[unsafe(method(listener:shouldAcceptNewConnection:fromSocketDevice:))]
        fn accept(
            &self,
            _l: &VZVirtioSocketListener,
            c: &VZVirtioSocketConnection,
            _d: &VZVirtioSocketDevice,
        ) -> bool {
            let mut channel = self.ivars().channel.borrow_mut();
            let Some(host) = channel.as_ref() else {
                return false.into();
            };
            let fd = unsafe { libc::fcntl(c.fileDescriptor(), libc::F_DUPFD_CLOEXEC, 3) };
            if fd < 0 {
                return false.into();
            }
            let guest = unsafe { UnixStream::from_raw_fd(fd) };
            let Ok(reverse_guest) = guest.try_clone() else {
                return false.into();
            };
            let Ok(reverse_host) = host.try_clone() else {
                return false.into();
            };
            let host = channel.take().unwrap();
            *self.ivars().connection.borrow_mut() = Some(c.retain());
            thread::spawn(move || pump(guest, host));
            thread::spawn(move || pump(reverse_host, reverse_guest));
            true
        }
    }
);
pub(in crate::sandbox::sessions) struct Endpoint {
    _delegate: Retained<Listener>,
    _listener: Retained<VZVirtioSocketListener>,
}
impl Endpoint {
    pub(in crate::sandbox::sessions) fn install(
        machine: &Machine,
        stream: UnixStream,
    ) -> Result<Self> {
        let mtm = MainThreadMarker::new().ok_or("VM workers require the main thread.")?;
        let this = Listener::alloc(mtm).set_ivars(Ivars {
            channel: RefCell::new(Some(stream)),
            connection: RefCell::default(),
        });
        let delegate: Retained<Listener> = unsafe { msg_send![super(this), init] };
        let listener = unsafe { VZVirtioSocketListener::new() };
        unsafe {
            listener.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            machine.device.setSocketListener_forPort(&listener, 7111);
        }
        Ok(Self {
            _delegate: delegate,
            _listener: listener,
        })
    }
}
