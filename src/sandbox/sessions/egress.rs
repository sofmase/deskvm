//! The guest can reach only this VM's read-only HTTPS service. The Mac worker
//! ties an accepted request to a live, authenticated command and a one-use grant.
use super::journal::Grant;
use super::send;
use super::*;
use crate::*;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::sync::{Condvar, atomic::AtomicBool};

const PORT: u32 = 7110;
const LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone)]
enum Access {
    Explicit(Grant),
    Tool {
        operation: String,
        automatic: bool,
        routes: std::collections::BTreeMap<String, String>,
        used: Arc<Mutex<std::collections::BTreeSet<String>>>,
    },
}
#[derive(Clone)]
struct Scope {
    access: Access,
    ticket: String,
    open: Arc<AtomicBool>,
}
#[derive(Default)]
struct State {
    scope: Option<Scope>,
    transfers: usize,
}
struct Gate {
    session: String,
    route: crate::sandbox::policy::Outbound,
    state: Mutex<State>,
    idle: Condvar,
}
impl Gate {
    fn begin(&self, access: Access) -> Result<String> {
        let ticket = unique()?;
        self.state.lock().unwrap().scope = Some(Scope {
            access,
            ticket: ticket.clone(),
            open: Arc::new(AtomicBool::new(true)),
        });
        Ok(ticket)
    }
    fn close(&self) {
        let mut state = self.state.lock().unwrap();
        if let Some(s) = state.scope.take() {
            s.open.store(false, Ordering::Release);
        }
        while state.transfers != 0 {
            state = self.idle.wait(state).unwrap();
        }
    }
    fn acquire(&self, ticket: &str) -> Result<Scope> {
        let mut state = self.state.lock().unwrap();
        let scope = state
            .scope
            .as_ref()
            .filter(|s| s.ticket == ticket)
            .ok_or("This command has no network grant.")?
            .clone();
        if state.transfers != 0 {
            return Err("The one-use request is already running.".into());
        }
        state.transfers += 1;
        Ok(scope)
    }
    fn request(&self, stream: &mut UnixStream, started: &mut bool) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fetch {
            ticket: String,
            host: String,
            path: String,
        }
        let data = frame(&mut BufReader::new(&*stream), 8192)?;
        let mut fetch: Fetch =
            serde_json::from_slice(&data).map_err(|_| "Invalid HTTPS request.")?;
        let scope = self.acquire(&fetch.ticket)?;
        let job = (|| {
            let mut db = Journal::open(&root())?;
            let grant = match &scope.access {
                Access::Explicit(g) => g.clone(),
                Access::Tool {
                    operation,
                    automatic,
                    routes,
                    used,
                } => {
                    let name = routes.get(&fetch.path).ok_or("Unknown tool path.")?;
                    if !fetch.host.is_empty() || !used.lock().unwrap().insert(fetch.path.clone()) {
                        return Err("Tool path unavailable or already consumed.".into());
                    }
                    let dest = self.route.resolve_resource(name)?;
                    let (host, alias) =
                        dest.split_once('/').ok_or("Expected an exact resource.")?;
                    fetch.host = host.to_owned();
                    fetch.path = format!("/{alias}");
                    let grant = db.tool_grant(&self.session, operation, dest, *automatic)?;
                    if let Err(e) = db.await_tool(&self.session, &grant, &scope.open) {
                        db.close_tool(&self.session, &grant)?;
                        return Err(e);
                    }
                    grant
                }
            };
            if !self.route.permits(&grant.host, &fetch.host, &fetch.path) {
                return Err("Destination does not match the approved host or resource.".into());
            }
            if !fetch.path.starts_with('/')
                || fetch.path.starts_with("//")
                || fetch.path.len() > 4096
                || fetch
                    .path
                    .bytes()
                    .any(|b| b.is_ascii_control() || b == b'\\' || b == b'#')
            {
                return Err("Invalid HTTPS request path.".into());
            }
            if !scope.open.load(Ordering::Acquire)
                || db.canceled(&self.session, &grant.operation, grant.version)?
            {
                if matches!(scope.access, Access::Tool { .. }) {
                    db.close_tool(&self.session, &grant)?;
                }
                return Err("Tool command ended.".into());
            }
            if let Err(e) = db.consume_network(&self.session, &grant) {
                if matches!(scope.access, Access::Tool { .. }) {
                    db.close_tool(&self.session, &grant)?;
                }
                return Err(e);
            }
            let live = || -> Result<()> {
                if !scope.open.load(Ordering::Acquire) || !db.network_live(&self.session, &grant)? {
                    return Err("Network request was revoked or expired.".into());
                }
                Ok(())
            };
            let response = (|| {
                let body = download(&self.route, &fetch.host, &fetch.path, &live)?;
                live()?;
                *started = true;
                send(stream, &json!({"ok":true,"bytes":body.len()}))?;
                for chunk in body.chunks(16384) {
                    live()?;
                    stream.write_all(chunk).map_err(|e| e.to_string())?;
                }
                Ok(())
            })();
            db.finish_network(&self.session, &grant, response.is_ok())?;
            response
        })();
        let mut state = self.state.lock().unwrap();
        state.transfers -= 1;
        self.idle.notify_all();
        job
    }
}

fn download(
    route: &crate::sandbox::policy::Outbound,
    host: &str,
    path: &str,
    live: &impl Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    live()?;
    let helper =
        crate::net_helper_path().ok_or("The bundled HTTPS proxy helper is unavailable.")?;
    let mut child = Command::new(helper)
        .arg("workspace-https")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().unwrap();
    let mut out = child.stdout.take().unwrap().take(LIMIT as u64 + 1);
    let mut err = child.stderr.take().unwrap().take(8192);
    let stdout = thread::spawn(move || {
        let mut data = Vec::new();
        out.read_to_end(&mut data).map(|_| data)
    });
    let stderr = thread::spawn(move || {
        let mut text = String::new();
        err.read_to_string(&mut text).map(|_| text)
    });
    let result: Result<std::process::ExitStatus> = (|| {
        send(
            &mut input,
            &json!({"host":host,"path":path,"proxy":route.proxy.to_string(),"trusted_ca":route.trusted_ca}),
        )?;
        loop {
            live()?;
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return Ok(status);
            }
            thread::sleep(Duration::from_millis(25));
        }
    })();
    drop(input);
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    let output = stdout
        .join()
        .map_err(|_| "HTTPS reader stopped.")?
        .map_err(|e| e.to_string())?;
    let diagnostic = stderr
        .join()
        .map_err(|_| "HTTPS reader stopped.")?
        .map_err(|e| e.to_string())?;
    if !result?.success() {
        return Err(diagnostic.trim().chars().take(512).collect());
    }
    if output.len() > LIMIT {
        return Err("Response exceeds 4 MiB.".into());
    }
    Ok(output)
}

struct ListenerIvars {
    gate: Arc<Gate>,
    sockets: RefCell<Vec<(Retained<VZVirtioSocketConnection>, Arc<AtomicBool>)>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind=MainThreadOnly]
    #[name = "DeskVMWorkspaceHTTPSListener"]
    #[ivars=ListenerIvars]
    struct Listener;
    unsafe impl NSObjectProtocol for Listener {}
    unsafe impl VZVirtioSocketListenerDelegate for Listener {
        #[unsafe(method(listener:shouldAcceptNewConnection:fromSocketDevice:))]
        fn accept(
            &self,
            _listener: &VZVirtioSocketListener,
            conn: &VZVirtioSocketConnection,
            _dev: &VZVirtioSocketDevice,
        ) -> bool {
            let mut sockets = self.ivars().sockets.borrow_mut();
            sockets.retain(|(_, done)| !done.load(Ordering::Acquire));
            if sockets.len() >= 4 {
                return false.into();
            }
            let fd = unsafe { libc::dup(conn.fileDescriptor()) };
            if fd < 0 {
                return false.into();
            }
            let mut stream = unsafe { UnixStream::from_raw_fd(fd) };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let done = Arc::new(AtomicBool::new(false));
            sockets.push((conn.retain(), done.clone()));
            let gate = self.ivars().gate.clone();
            thread::spawn(move || {
                let mut started = false;
                if let Err(error) = gate.request(&mut stream, &mut started)
                    && !started
                {
                    let _ = send(&mut stream, &json!({"ok":false,"error":error}));
                }
                let _ = stream.shutdown(std::net::Shutdown::Both);
                done.store(true, Ordering::Release);
            });
            true
        }
    }
);
pub(super) struct Endpoint {
    _listener: Retained<VZVirtioSocketListener>,
    _delegate: Retained<Listener>,
    gate: Arc<Gate>,
}
impl Endpoint {
    pub(super) fn install(machine: &Machine, session: &Session) -> Result<Self> {
        let route = session
            .policy
            .outbound
            .clone()
            .ok_or("Missing outbound route.")?;
        if crate::net_helper_path().is_none() {
            return Err("The configured HTTPS helper is unavailable.".into());
        }
        let gate = Arc::new(Gate {
            session: session.session.clone(),
            route,
            state: Mutex::new(State::default()),
            idle: Condvar::new(),
        });
        let mtm = MainThreadMarker::new().ok_or("VM workers require the main thread.")?;
        let this = Listener::alloc(mtm).set_ivars(ListenerIvars {
            gate: gate.clone(),
            sockets: RefCell::default(),
        });
        let delegate: Retained<Listener> = unsafe { msg_send![super(this), init] };
        let listener = unsafe { VZVirtioSocketListener::new() };
        unsafe {
            listener.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            machine.device.setSocketListener_forPort(&listener, PORT);
        }
        Ok(Self {
            _listener: listener,
            _delegate: delegate,
            gate,
        })
    }
    pub(super) fn begin(&self, grant: Grant) -> Result<String> {
        self.gate.begin(Access::Explicit(grant))
    }
    pub(super) fn begin_tool(
        &self,
        operation: String,
        tool: &crate::sandbox::tool::Tool,
    ) -> Result<String> {
        self.gate.begin(Access::Tool {
            operation,
            automatic: tool.approval == crate::sandbox::tool::Approval::Automatic,
            routes: tool.routes.clone(),
            used: Default::default(),
        })
    }
    pub(super) fn close(&self) {
        self.gate.close();
    }
}
