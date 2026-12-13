//! The Mac library owns the workspace broker. Each retained VM runs in a child
//! process with inherited pipes. Only the broker accepts authenticated tool calls.
use super::{Machine, Slot};
use crate::vms_root;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod comparison;
pub(crate) mod agent;
mod egress;
mod journal;
mod lifecycle;
pub(super) mod output;
mod parking_probe;
mod recovery;
pub(crate) mod links;
mod scheduler;
mod worker_lock;
pub(crate) mod window;
use journal::Journal;
pub(crate) use journal::{AttentionItem, AttentionKind, Session, TaskState};
pub(crate) use journal::LifecycleAction;
pub(crate) use journal::disposable;
type Result<T> = std::result::Result<T, String>;
const REQUEST_LIMIT: usize = 1024 * 1024;
const REPLY_LIMIT: usize = 104 * 1024 * 1024;
static SERVICE: OnceLock<Arc<Mutex<Broker>>> = OnceLock::new();

fn root() -> PathBuf {
    vms_root().join(".workspaces")
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn unique() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}
pub(crate) fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub(crate) fn workspace_id(client:&str,project:&str,copy:Option<&str>)->String{
    digest(&serde_json::to_vec(&("deskvm.agent",client,project,copy)).unwrap_or_default())
}
fn name(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
        return Err("Names and request identifiers must contain 1–128 printable bytes.".into());
    }
    Ok(())
}
fn frame<R: BufRead>(input: &mut R, limit: usize) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    use std::io::Read;
    input
        .take((limit + 1) as u64)
        .read_until(b'\n', &mut buffer)
        .map_err(|e| e.to_string())?;
    if buffer.len() > limit || buffer.pop() != Some(b'\n') {
        return Err("Missing or oversized workspace message.".into());
    }
    Ok(buffer)
}
fn send(writer: &mut impl Write, value: &impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *writer, value).map_err(|e| e.to_string())?;
    writer
        .write_all(b"\n")
        .and_then(|_| writer.flush())
        .map_err(|e| e.to_string())
}
fn guest_result(result: super::GuestResult) -> Value {
    json!({"outcome":if result.canceled{"canceled"}else{"exited"},"exit_code":result.code,"stdout":String::from_utf8_lossy(&result.stdout),"stderr":String::from_utf8_lossy(&result.stderr)})
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    token: String,
    request: Request,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct ForkSource {
    pub session: String,
    pub run: String,
    pub version: i64,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    WorkspaceProfile {
        project: String,
    },
    ReportTask {
        session: String, run: String, version: i64, revision: i64,
        state: TaskState, #[serde(default)] summary: String, review_revision: Option<i64>,
    },
    Lifecycle {
        session: String,
        run: String,
        version: i64,
        request_id: String,
        operation: LifecycleAction,
    },
    Offers {
        project: String,
        conversation: String,
    },
    AcceptOffer {
        offer: String,
        project: String,
        conversation: String,
    },
    ActivityLink {
        session: String,
        run: String,
    },
    WindowObserve {
        session: String,
        run: String,
        version: i64,
        after: Option<u64>,
        #[serde(default)]
        image: bool,
    },
    WindowInput {
        session: String,
        run: String,
        version: i64,
        operation: String,
        window: u32,
        event: window::Input,
    },

    Owner {
        command: OwnerCommand,
    },
    Acquire {
        request_id: String,
        conversation: String,
        project: String,
        profile: String,
        ttl_seconds: Option<u32>,
        run_seconds: Option<u32>,
        from_baseline_of: Option<ForkSource>,
    },
    Reconnect {
        session: String,
        run: String,
        #[serde(default)]
        after: i64,
    },
    RequestNetwork {
        session: String,
        run: String,
        version: i64,
        request_id: String,
        operation: String,
        host: Option<String>,
        resource: Option<String>,
        seconds: u32,
    },
    Exec {
        network_grant: Option<String>,
        #[serde(default)]
        stream: bool,
        session: String,
        run: String,
        version: i64,
        operation: String,
        argv: Vec<String>,
        timeout: u32,
    },
    CommandOutput {
        session: String,
        run: String,
        version: i64,
        operation: String,
        cursor: Option<output::Cursor>,
    },
    Cancel {
        session: String,
        run: String,
        version: i64,
        operation: String,
    },
    Ask {
        session: String,
        run: String,
        version: i64,
        operation: String,
        question: String,
        help_seconds: Option<u32>,
    },
    Release {
        session: String,
        run: String,
        version: i64,
    },
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum OwnerCommand {
    AccessHistory {session:String},
    Extend {
        session: String,
        version: i64,
        seconds: u32,
    },
    Keep {
        session: String,
        version: i64,
    },
    Attention,
    AcknowledgeReview { session: String, run: String, review_revision: i64 },
    Lifecycle {
        session: String,
        version: i64,
        request_id: String,
        operation: LifecycleAction,
    },
    ParkingStorage { gib: Option<u64> },
    CreateCopies {
        request_id: String,
        client: String,
        names: Vec<String>,
        ttl_seconds: u32,
        from_baseline_of: Option<ForkSource>,
    },
    Offer {
        session: String,
        version: i64,
        conversation: String,
        seconds: u32,
    },
    CancelOffer {
        session: String,
        version: i64,
    },
    ResolveLink {
        url: String,
    },
    WindowObserve {
        session: String,
        version: i64,
        after: Option<u64>,
        #[serde(default)]
        image: bool,
    },
    WindowInput {
        session: String,
        version: i64,
        operation: String,
        window: u32,
        event: window::Input,
    },

    Activity {
        #[serde(default)]
        include_disposable: bool,
    },
    Capacity {
        limits: Option<super::Limits>,
    },
    StopDisposable {
        invocation_id: String,
    },
    NetworkDecision {
        session: String,
        version: i64,
        request: String,
        decision: String,
    },
    Review {
        session: String,
        version: i64,
    },
    RecoverReview {
        session: String,
        version: i64,
    },
    Finalize {
        session: String,
        version: i64,
        capture: String,
        review: String,
        retention_seconds: u32,
    },
    SavedResults,
    SavedResult {
        result: String,
    },
    CompareSaved {
        left: String,
        right: String,
    },
    DeleteResult {
        result: String,
    },
    ExportResult {
        result: String,
        review: String,
        path: PathBuf,
    },
    Compare {
        left: String,
        left_version: i64,
        right: String,
        right_version: i64,
    },
    Export {
        session: String,
        version: i64,
        review: String,
        path: PathBuf,
    },
    Take {
        session: String,
        version: i64,
    },
    Return {
        session: String,
        version: i64,
        note: String,
    },
    Decline {
        session: String,
        version: i64,
        note: String,
    },
    Exec {
        session: String,
        version: i64,
        operation: String,
        argv: Vec<String>,
        timeout: u32,
    },
    End {
        session: String,
        version: i64,
    },
    Revoke {
        client: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Job {
    argv: Vec<String>,
    timeout: u32,
    // Keep the fingerprint of existing blocking commands identical.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant: Option<String>,
}
fn validate_job(job: &Job) -> Result<()> {
    if !(1..=600).contains(&job.timeout)
        || job.argv.first().is_none_or(String::is_empty)
        || job.argv.iter().any(|a| a.contains('\0'))
        || job.argv.iter().map(|a| a.len() + 1).sum::<usize>() > super::MAX_REQUEST
    {
        return Err("Invalid command arguments or timeout.".into());
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WorkerRequest {
    StartBrowser,
    Park { generation: String, version: i64 },
    Execute {
        operation: String,
        job: Job,
        network: Option<journal::Grant>,
    },
    Cancel {
        operation: String,
    },
}

struct Worker {
    streams: Mutex<HashMap<String, output::Stream>>,
    slot: Mutex<Option<Slot>>,
    window: Option<Arc<window::Link>>,
    child: Mutex<Child>,
    input: Mutex<ChildStdin>,
    output: Mutex<BufReader<ChildStdout>>,
}
impl Worker {
    fn spawn(id: &str, browser: bool, slot: Slot) -> Result<Self> {
        let guard = worker_lock::Guard::acquire(&root(), id)?
            .ok_or("Workspace already has a live worker.")?;
        guard.mark_managed()?;
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        command
            .args(["workspace", "worker", id])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        slot.attach(&mut command);
        guard.attach(&mut command);
        let (window, child_socket) = if browser {
            let (parent, child) = UnixStream::pair().map_err(|e| e.to_string())?;
            window::transport::attach(&mut command, &child);
            (Some(window::Link::new(parent)?), Some(child))
        } else {
            (None, None)
        };
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        // The child owns this exclusion through its complete VM lifetime. Do not
        // keep the parent reference in Worker: old request Arcs may outlive exit.
        drop(guard);
        drop(child_socket);
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Ok(Self {
            streams: Mutex::new(HashMap::new()),
            slot: Mutex::new(Some(slot)),
            window,
            child: Mutex::new(child),
            input: Mutex::new(input),
            output: Mutex::new(output),
        })
    }
    fn issue(&self, req: &WorkerRequest) -> Result<()> {
        send(&mut *self.input.lock().unwrap(), req)
    }
    fn receive(&self) -> Result<Value> {
        let bytes = frame(&mut *self.output.lock().unwrap(), REPLY_LIMIT)?;
        let reply: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if let Some(error) = reply["error"].as_str() {
            return Err(error.to_owned());
        }
        Ok(reply)
    }
    fn kill(&self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        if child.wait().is_ok() {
            // Request callbacks can retain an Arc after exit. Capacity follows
            // the process lifetime, not those unrelated references.
            self.slot.lock().unwrap().take();
        }
    }
}

fn worker(id: &str) -> Result<()> {
    let mut timing = super::startup::Trace::new();
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid workspace reference.".into());
    }
    // Adopt before touching the disk or launching helpers; CLOEXEC is restored.
    // This entry point only runs in its own CLI process. Keep both exclusions
    // until process exit, including asynchronous VZ teardown and error reporting.
    let _worker_guard = std::mem::ManuallyDrop::new(worker_lock::Guard::inherited(&root(), id)?);
    // Acquire the same machine budget as disposable commands.
    let _slot = std::mem::ManuallyDrop::new(Slot::inherited(&vms_root().join(".sandboxes"))?);
    let session = Journal::open(&root())?.get(id)?;
    let lazy = session.policy.lightweight && session.policy.browser;
    let channel = window::transport::inherited(session.policy.browser)?;
    enum Work {
        Execute(String, Job, Arc<super::AtomicBool>, Option<journal::Grant>),
        Park(String, i64),
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        let mut active: Option<(String, Arc<super::AtomicBool>)> = None;
        while let Ok(bytes) = frame(&mut input, REQUEST_LIMIT) {
            match serde_json::from_slice::<WorkerRequest>(&bytes) {
                Ok(WorkerRequest::StartBrowser) if lazy => {
                    super::OPEN_BROWSER.store(true, Ordering::Release);
                }
                Ok(WorkerRequest::StartBrowser) => break,
                Ok(WorkerRequest::Execute {
                    operation,
                    job,
                    network,
                }) => {
                    let flag = Arc::new(super::AtomicBool::new(false));
                    active = Some((operation.clone(), flag.clone()));
                    if tx.send(Work::Execute(operation, job, flag, network)).is_err() {
                        break;
                    }
                }
                Ok(WorkerRequest::Park { generation, version }) => {
                    active = None;
                    if tx.send(Work::Park(generation, version)).is_err() { break; }
                }
                Ok(WorkerRequest::Cancel { operation }) => {
                    if let Some((id, flag)) = &active
                        && id == &operation
                    {
                        flag.store(true, Ordering::Release);
                    }
                }
                Err(_) => break,
            }
        }
        super::INTERRUPTED.store(true, Ordering::Relaxed);
    });
    let baseline = session.baseline.as_deref();
    session.policy.validate()?;
    super::templates::check_launch(&session.policy, baseline)?;
    let restoring = session.phase == "restoring";
    let (machine, dir, mac) = if restoring {
        lifecycle::restore(&session)?
    } else {
        if session.phase != "preparing" || session.expires <= now() {
            return Err("Workspace is no longer admitted for launch.".into());
        }
        let dir = root().join(id);
        // Fresh launch is exclusive and must never overwrite an existing VM.
        let _launch = OpenOptions::new().create_new(true).write(true).mode(0o600)
            .open(dir.join("launched")).map_err(|e| format!("Workspace cannot be launched: {e}"))?;
        let mac = super::prepare_traced(
            &dir, baseline, &session.policy, session.profile == "approved_https",
            |phase| timing.mark(phase),
        )?;
        let machine = Machine::boot(&dir, &mac, &session.policy)?;
        (machine, dir, mac)
    };
    timing.mark(if restoring { "vm_restored_paused" } else { "vm_started" });
    if super::INTERRUPTED.load(Ordering::Acquire) {
        return Err("The workspace library disconnected during preparation.".into());
    }
    let _window = channel
        .map(|stream| window::transport::Endpoint::install(&machine, stream))
        .transpose()?;
    let network = if session.profile == "approved_https" {
        Some(egress::Endpoint::install(&machine, &session)?)
    } else {
        None
    };
    if restoring { machine.resume()?; }
    timing.mark("endpoints_installed");
    let probe = if baseline.is_some() {
        b"/usr/bin/test\0-f\0/run/deskvm-import-ready".to_vec()
    } else {
        b"/usr/bin/true".to_vec()
    };
    let ready = machine.execute(probe, Duration::from_secs(30), true)?;
    if ready.code != 0 {
        return Err(format!(
            "Guest readiness check failed: {}",
            String::from_utf8_lossy(&ready.stderr)
                .chars()
                .take(600)
                .collect::<String>()
        ));
    }
    // During a streaming job the guest reader thread also writes to this pipe.
    let mut output = io::stdout();
    timing.mark("guest_command_ready");
    timing.finish(&dir);
    // Only an already active restored page needs the initial bridge handshake.
    let deferred = lazy && (!restoring || machine.execute(
        b"/usr/bin/test\0-f\0/run/deskvm-browser-ready".to_vec(),
        Duration::from_secs(5),
        true,
    )?.code != 0);
    send(&mut output, &json!({"ready":true,"park_error":machine.park_error,"deferred":deferred}))?;
    loop {
        machine.poll_browser();
        match rx.try_recv() {
            Ok(Work::Park(generation, version)) => {
                match lifecycle::save(&machine, &dir, &mac, id, &generation, version) {
                    Ok(()) => { send(&mut output, &json!({"saved":true}))?; break; }
                    Err(error) => send(&mut output, &json!({"parking_error":error}))?,
                }
            }
            Ok(Work::Execute(operation, mut job, flag, grant)) => {
                validate_job(&job)?;
                let tool = session.policy.outbound.as_ref().and_then(|r|
                    r.tools.iter().enumerate().find(|(_, t)| t.argv==job.argv));
                if let (Some((index,t)), Some(endpoint), None) = (tool,&network,&grant) {
                    let ticket=endpoint.begin_tool(operation,t)?;
                    job.argv.splice(0..0,["/usr/local/lib/deskvm/tool_bridge.py".into(),index.to_string(),ticket]);
                } else if let Some(g) = grant {
                    let ticket = network
                        .as_ref()
                        .ok_or("Missing HTTPS endpoint.")?
                        .begin(g)?;
                    job.argv.splice(
                        0..0,
                        [
                            "/usr/bin/env".into(),
                            format!("DESKVM_HTTPS_TICKET={ticket}"),
                        ],
                    );
                }
                let destination = if job.stream {
                    super::CommandOutput::WorkerPipe
                } else {
                    super::CommandOutput::Capture
                };
                let result = machine.execute_cancelable(
                    job.argv.join("\0").into_bytes(),
                    Duration::from_secs(job.timeout.into()),
                    destination,
                    Some(&flag),
                );
                if let Some(endpoint) = &network {
                    endpoint.close();
                }
                send(&mut output, &guest_result(result?))?;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                super::pump(Instant::now() + Duration::from_secs(1))?;
            }
        }
    }
    machine.stop()
}

struct Broker {
    last_polled_attention: Vec<AttentionItem>,
    admin_key: String,
    db: Journal,
    workers: HashMap<String, Arc<Worker>>,
    recovering: std::collections::HashSet<String>,
    recovery_retry: HashMap<String, Instant>,
    _lock: File,
}
type Shared = Arc<Mutex<Broker>>;

fn remove_workspace_disk(id: &str) -> Result<bool> {
    let Some(guard) = worker_lock::Guard::acquire(&root(), id)? else {
        return Ok(false);
    };
    // Workers from earlier builds only hold capacity locks. An empty new lock
    // cannot prove their retirement, so keep all slots reserved while cleaning.
    let _legacy = if guard.is_managed()? {
        None
    } else {
        let Some(slots) = super::capacity::idle_guard(&vms_root().join(".sandboxes"))? else {
            return Ok(false);
        };
        Some(slots)
    };
    for path in [root().join(id), lifecycle::directory(id)?] {
        lifecycle::remove(&path)?;
    }
    Ok(true)
}

fn cleanup(b: &Broker, id: &str) -> Result<bool> {
    if !remove_workspace_disk(id)? {
        return Ok(false);
    }
    b.db.cleaned(id)?;
    Ok(true)
}

// Close the tool run separately from deleting the VM. Re-check at every
// broker entrance, including wake from sleep before the sweeper has run.
fn enforce_runs(b: &mut Broker) -> Result<()> {
    for id in b.db.due_runs()? {
        let mut s = b.db.get(&id)?;
        if s.expires <= now() {
            continue;
        }
        if matches!(s.phase.as_str(), "queued" | "preparing") {
            // No user-accessible state has ever been acknowledged.
            terminate(b, &id, "expired")?;
            continue;
        }
        if !s.retained() && matches!(s.phase.as_str(), "resume_queued" | "restoring") {
            if b.db.cancel_resume(&id, &unique()?, "owner", s.version)? {
                if let Some(worker) = b.workers.remove(&id) {
                    worker.kill();
                }
            }
            s = b.db.get(&id)?;
        }
        b.db.retain(&s, false)?;
        if s.phase != "ready" {
            continue;
        }
        fence_changed(b, &s)?;
        if s.owner == "agent"
            && let Some(operation) = s.active
        {
            let result = b
                .workers
                .get(&id)
                .ok_or_else(|| "Missing worker at run cutoff.".to_owned())
                .and_then(|worker| worker.issue(&WorkerRequest::Cancel { operation }));
            if let Err(error) = result {
                lost(b, &id, &error)?;
            }
        }
    }
    Ok(())
}

fn terminate(b: &mut Broker, id: &str, phase: &str) -> Result<()> {
    // Revoke access before terminating the VM. Retention also clears saved tool output.
    b.db.end(id, phase)?;
    if let Some(worker) = b.workers.remove(id) {
        worker.kill();
    }
    // Access has already ended. Filesystem errors cannot undo that transaction
    // or prevent a multi-session revocation from visiting the remaining VMs.
    if let Err(error) = cleanup(b, id) {
        eprintln!("Ended workspace cleanup: {error}");
    }
    Ok(())
}
fn lost(b: &mut Broker, id: &str, reason: &str) -> Result<()> {
    if let Some(w) = b.workers.remove(id) {
        w.kill();
    }
    let s = b.db.get(id)?;
    if matches!(s.phase.as_str(), "parking" | "recovery_pending") {
        // A complete save may have outlived the worker's acknowledgement.
        // Recovery validates it only after taking the stable retirement lock.
        return Ok(());
    }
    if s.phase == "restoring" {
        if let Some(runtime) = b.db.runtime(id)? {
            return b.db.lifecycle_failed(id, &runtime.generation, runtime.attempt.as_deref(), s.version, reason);
        }
    }
    let preparing = s.phase == "preparing";
    b.db.lost(id, reason)?;
    if preparing {
        b.db.queue_cleanup(id)?;
        if let Err(error) = cleanup(b, id) {
            eprintln!("Interrupted workspace cleanup: {error}");
        }
    }
    Ok(())
}

pub(crate) fn start() -> Result<()> {
    let dir = root();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join("owner.lock"))
        .map_err(|e| e.to_string())?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("Workspace library already running.".into());
    }
    let db = Journal::open(&dir)?;
    db.reconcile()?;
    let admin_key = unique()? + &unique()?;
    let keyfile = dir.join("owner.key");
    let temporary = dir.join(format!("owner-{}.tmp", unique()?));
    let mut key = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    key.write_all(admin_key.as_bytes())
        .and_then(|_| key.sync_all())
        .and_then(|_| fs::rename(&temporary, &keyfile))
        .map_err(|e| e.to_string())?;
    let broker = Arc::new(Mutex::new(Broker {
        last_polled_attention: Vec::new(),
        admin_key,
        db,
        workers: HashMap::new(),
        recovering: std::collections::HashSet::new(),
        recovery_retry: HashMap::new(),
        _lock: lock,
    }));
    let path = dir.join("broker.sock");
    if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    let listener = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    SERVICE
        .set(broker.clone())
        .map_err(|_| "Workspace service already started.")?;
    let sweeper = broker.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            let mut b = sweeper.lock().unwrap();
            if let Ok(ids) = b.db.cleanup_pending() {
                for id in ids {
                    if let Err(e) = cleanup(&b, &id) {
                        eprintln!("Workspace cleanup: {e}");
                    }
                }
            }
            let _ = b.db.expire_results();
            scheduler::reap(&mut b);
            if let Ok(ids) = b.db.revoked_sessions() {
                for id in ids {
                    if let Err(error) = terminate(&mut b, &id, "ended") {
                        eprintln!("Revoked workspace cleanup: {error}");
                    }
                }
            }
            if let Err(e) = b.db.reconcile_network() {
                eprintln!("Workspace grants: {e}");
            }
            if let Ok(ids) = b.db.expired(now()) {
                for id in ids {
                    if let Err(e) = terminate(&mut b, &id, "expired") {
                        eprintln!("Workspace expiry: {e}");
                    }
                }
            }
            if let Err(e) = enforce_runs(&mut b) {
                eprintln!("Workspace run cutoff: {e}");
            }
            if let Err(e) = lifecycle::sweep(&sweeper, &mut b) {
                eprintln!("Workspace recovery: {e}");
            }
            if let Err(e) = recovery::sweep(&b) {
                eprintln!("File recovery cleanup: {e}");
            }
            if let Err(e) = scheduler::admit(&sweeper, &mut b) {
                eprintln!("Workspace queue: {e}");
            }
        }
    });
    thread::spawn(move || {
        let clients = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming().flatten() {
            if clients.fetch_add(1, Ordering::Relaxed) >= 16 {
                clients.fetch_sub(1, Ordering::Relaxed);
                continue;
            }
            let b = broker.clone();
            let counter = clients.clone();
            thread::spawn(move || {
                serve(&b, stream);
                counter.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
    Ok(())
}

fn serve(b: &Shared, mut stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let result = (|| {
        let bytes = frame(&mut BufReader::new(&stream), REQUEST_LIMIT)?;
        let envelope: Envelope = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if let Request::Owner { command } = envelope.request {
            if b.lock().unwrap().admin_key != envelope.token {
                return Err("Owner permission required.".into());
            }
            return owner(b, command);
        }
        dispatch(b, &envelope.token, envelope.request)
    })();
    let reply = match result {
        Ok(r) => json!({"ok":true,"result":r}),
        Err(e) => json!({"ok":false,"error":e}),
    };
    let _ = send(&mut stream, &reply);
}

fn dispatch(shared: &Shared, token: &str, req: Request) -> Result<Value> {
    let mut b = shared.lock().unwrap();
    let client = &b.db.authenticate(token)?;
    if !matches!(req, Request::WorkspaceProfile { .. }) {
        enforce_runs(&mut b)?;
    }
    match req {
        Request::WorkspaceProfile { project } => {
            name(&project)?;
            b.db.workspace_profile(client, &project)
        }
        Request::ReportTask {session, run, version, revision, state, summary, review_revision} => {
            let s=b.db.authorized(client,&session,&run)?;
            Ok(json!(b.db.report_task(&s,version,revision,state,&summary,review_revision)?))
        }
        Request::Lifecycle { session, run, version, request_id, operation } => {
            let s = b.db.authorized(client, &session, &run)?;
            lifecycle::request(shared, b, s, operation, &request_id, version, "agent")
        }
        Request::Offers {
            project,
            conversation,
        } => {
            name(&project)?;
            name(&conversation)?;
            b.db.offers(client, &project, &conversation)
        }
        Request::AcceptOffer {
            offer,
            project,
            conversation,
        } => {
            name(&offer)?;
            name(&project)?;
            name(&conversation)?;
            if let Some(reply) =
                b.db.accepted_offer(client, &offer, &project, &conversation)?
            {
                return Ok(reply);
            }
            let s =
                b.db.begin_adoption(client, &offer, &project, &conversation)?;
            let result = (|| -> Result<Value> {
                let link = if s.policy.browser {
                    Some(graphical(&b, &s.session)?)
                } else {
                    None
                };
                // Agent input is fenced at the next epoch before the durable
                // grant becomes visible. Any failure leaves admission closed.
                b.db.complete_adoption(&s, &offer, |version, owner| {
                    link.as_ref()
                        .ok_or("Missing window endpoint.")?
                        .fence(version, owner)
                })?;
                b.db.accepted_offer(client, &offer, &project, &conversation)?
                    .ok_or("Adoption result unavailable.".into())
            })();
            if let Err(error) = &result {
                let _ = lost(&mut b, &s.session, error);
            }
            result
        }
        Request::ActivityLink { session, run } => {
            let s = b.db.authorized(client, &session, &run)?;
            Ok(json!({"url":links::url(&s)?}))
        }
        Request::WindowObserve {
            session,
            run,
            version,
            after,
            image,
        } => {
            let s = b.db.authorized(client, &session, &run)?;
            observe_window(shared, b, &s, version, after, image, false)
        }
        Request::WindowInput {
            session,
            run,
            version,
            operation,
            window,
            event,
        } => {
            let s = b.db.authorized(client, &session, &run)?;
            input_window(shared, b, &s, version, &operation, window, &event, false)
        }
        Request::Owner { .. } => Err("Owner permission required.".into()),
        Request::Acquire {
            request_id,
            conversation,
            project,
            profile,
            ttl_seconds,
            run_seconds,
            from_baseline_of,
        } => {
            for v in [&request_id, &conversation, &project] {
                name(v)?;
            }
            let ttl_seconds =
                ttl_seconds.unwrap_or(1800.min(b.db.client_policy(client)?.max_ttl_seconds));
            if !matches!(profile.as_str(), "offline" | "approved_https")
                || !(10..=86400).contains(&ttl_seconds)
            {
                return Err(
                    "Choose offline or approved_https and a lifetime of 10–86400 seconds.".into(),
                );
            }
            if run_seconds.is_some_and(|n| n == 0 || n > ttl_seconds) {
                return Err("Choose a positive run duration within the workspace lifetime.".into());
            }
            // Keep the previous acquisition fingerprint for unchanged callers.
            let args = (
                &conversation,
                &project,
                &profile,
                ttl_seconds,
                &from_baseline_of,
            );
            let encoded = match run_seconds {
                Some(limit) => serde_json::to_vec(&(args, limit)),
                None => serde_json::to_vec(&args),
            }
            .map_err(|e| e.to_string())?;
            let fingerprint = digest(&encoded);
            if let Some(previous) = b.db.acquisition(client, &request_id, &fingerprint)? {
                if previous.expires <= now()
                    && !matches!(previous.phase.as_str(), "ended" | "expired" | "finalized")
                {
                    terminate(&mut b, &previous.session, "expired")?;
                }
                scheduler::admit(shared, &mut b)?;
                return Ok(b.db.get(&previous.session)?.agent_state());
            }
            let parent = if let Some(source) = from_baseline_of {
                let parent = b.db.authorized(client, &source.session, &source.run)?;
                if parent.phase != "ready"
                    || parent.version != source.version
                    || parent.owner != "agent"
                    || parent.expires <= now()
                    || parent.project != project
                {
                    return Err("Source workspace is unavailable or control changed.".into());
                }
                Some(parent)
            } else {
                None
            };
            let limits = super::capacity::Limits::read(&vms_root().join(".sandboxes"))?;
            let policy = b.db.client_policy(client)?;
            if policy.memory_gib > limits.memory_gib {
                return Err(format!(
                    "This VM requires {} GiB; the library's agent RAM budget is {} GiB.",
                    policy.memory_gib, limits.memory_gib
                ));
            }
            let (s, new) = b.db.acquire_timed(
                client,
                &request_id,
                &conversation,
                &project,
                ttl_seconds,
                parent.as_ref(),
                &profile,
                Some(&fingerprint),
                run_seconds,
            )?;
            let _ = new;
            scheduler::admit(shared, &mut b)?;
            Ok(b.db.get(&s.session)?.agent_state())
        }
        Request::Reconnect {
            session,
            run,
            after,
        } => {
            let mut s = b.db.bound(client, &session, &run)?;
            if s.expires <= now() && !matches!(s.phase.as_str(), "ended" | "expired" | "finalized")
            {
                terminate(&mut b, &session, "expired")?;
                s = b.db.get(&session)?;
            }
            let events = if s.deadlines.closed()
                && !matches!(s.phase.as_str(), "expired" | "ended" | "finalized")
            {
                b.db.stopped_events(&session, after)?
            } else {
                b.db.events(&session, after)?
            };
            Ok(json!({"workspace":s.agent_state(),"events":events}))
        }
        Request::RequestNetwork {
            session,
            run,
            version,
            request_id,
            operation,
            host,
            resource,
            seconds,
        } => {
            name(&request_id)?;
            name(&operation)?;
            let s = b.db.authorized(client, &session, &run)?;
            let destination = match (host.as_deref(), resource.as_deref()) {
                (Some(host), None) => host,
                (None, Some(key)) => s.policy.outbound.as_ref()
                    .ok_or("No resources in this profile.")?.resolve_resource(key)?,
                _ => return Err("Choose one resource or one HTTPS destination.".into()),
            };
            b.db.request_network(&s, version, &request_id, &operation, destination, seconds)
        }
        Request::Exec {
            network_grant,
            stream,
            session,
            run,
            version,
            operation,
            argv,
            timeout,
        } => {
            let job = Job {
                argv,
                timeout,
                stream,
                grant: network_grant,
            };
            validate_job(&job)?;
            name(&operation)?;
            let s = b.db.authorized(client, &session, &run)?;
            execute(shared, b, s, &operation, version, job, false)
        }
        Request::CommandOutput { session, run, version, operation, cursor } => {
            let s = b.db.authorized(client, &session, &run)?;
            output::page(&b, &s, version, &operation, cursor)
        }
        Request::Cancel {
            session,
            run,
            version,
            operation,
        } => {
            name(&operation)?;
            let s = b.db.authorized(client, &session, &run)?;
            if s.phase != "ready"
                || s.expires <= now()
                || s.owner != "agent"
                || s.version != version
            {
                return Err("Control changed or workspace is unavailable.".into());
            }
            let outcome = b.db.cancel(&s, &operation, version)?;
            if outcome == "cancel_requested" && s.active.as_deref() == Some(&operation) {
                let result = b
                    .workers
                    .get(&session)
                    .ok_or("Workspace unavailable.")?
                    .issue(&WorkerRequest::Cancel {
                        operation: operation.clone(),
                    });
                if let Err(error) = result {
                    lost(&mut b, &session, &error)?;
                    return Err(error);
                }
            }
            Ok(json!({"operation":operation,"outcome":outcome}))
        }
        Request::Ask {
            session,
            run,
            version,
            operation,
            question,
            help_seconds,
        } => {
            name(&operation)?;
            if question.trim().is_empty() || question.len() > 2048 {
                return Err("Supply a question of at most 2048 bytes.".into());
            }
            let s = b.db.authorized(client, &session, &run)?;
            let mut reply = b.db.ask(&s, version, &operation, &question, help_seconds)?;
            fence_changed(&mut b, &s)?;
            // Replayed decisions still navigate to the current authorized run.
            if let Ok(url) = links::url(&b.db.get(&s.session)?) {
                reply["activity_url"] = json!(url);
            }
            Ok(reply)
        }
        Request::Release {
            session,
            run,
            version,
        } => {
            let s = b.db.authorized(client, &session, &run)?;
            if matches!(s.phase.as_str(), "ended" | "expired" | "finalized") {
                return Ok(json!(s));
            }
            if s.version != version || s.owner != "agent" {
                return Err("Control changed; reconnect before releasing.".into());
            }
            terminate(&mut b, &session, "ended")?;
            Ok(json!(b.db.get(&session)?))
        }
    }
}

fn graphical(b: &Broker, id: &str) -> Result<Arc<window::Link>> {
    b.workers
        .get(id)
        .and_then(|w| w.window.clone())
        .ok_or_else(|| "This workspace has no managed window.".into())
}
fn window_owner(s: &Session) -> &'static str {
    match s.owner.as_str() {
        "human" | "taking" => "human",
        "agent" => "agent",
        _ => "nobody",
    }
}

fn fence_changed(b: &mut Broker, s: &Session) -> Result<()> {
    let current = b.db.get(&s.session)?;
    if current.version == s.version {
        return Ok(());
    }
    if let Some(worker) = b.workers.get(&s.session) {
        worker.streams.lock().unwrap().clear();
    }
    if !s.policy.browser {
        return Ok(());
    }
    let owner = window_owner(&current);
    if let Err(e) = graphical(b, &s.session)?.fence(current.version, owner) {
        lost(b, &s.session, &e)?;
        return Err(e);
    }
    Ok(())
}
fn observe_window(
    shared: &Shared,
    b: std::sync::MutexGuard<'_, Broker>,
    s: &Session,
    version: i64,
    after: Option<u64>,
    image: bool,
    human: bool,
) -> Result<Value> {
    let allowed = |s: &Session| {
        s.phase == "ready"
            && s.version == version
            && s.expires > now()
            && (human || (s.owner == "agent" && !s.deadlines.closed()))
    };
    if !allowed(s) {
        return Err("Control changed or workspace is unavailable.".into());
    }
    let link = graphical(&b, &s.session)?;
    let starting = link.request_start(|| {
        b.workers.get(&s.session).ok_or("Workspace VM unavailable.")?
            .issue(&WorkerRequest::StartBrowser)
    })?;
    drop(b);
    if starting {
        // Cold startup must not hold the Library lock. Ownership may change
        // while we wait, so fence the live endpoint for its current owner.
        link.wait_picture()?;
        let b = shared.lock().unwrap();
        let current = b.db.get(&s.session)?;
        if current.phase != "ready" || current.expires <= now()
            || !Arc::ptr_eq(&link, &graphical(&b, &s.session)?)
        {
            return Err("Workspace changed during browser startup.".into());
        }
        link.activate(current.version, window_owner(&current))?;
        if !allowed(&current) {
            return Err("Control changed during browser startup.".into());
        }
    }
    let result = link.observe(after, image)?;
    if !allowed(&shared.lock().unwrap().db.get(&s.session)?) {
        return Err("Control changed during observation.".into());
    }
    Ok(result)
}
fn input_window(
    shared: &Shared,
    mut b: std::sync::MutexGuard<'_, Broker>,
    s: &Session,
    version: i64,
    op: &str,
    window: u32,
    event: &window::Input,
    human: bool,
) -> Result<Value> {
    name(op)?;
    let actor = if human { "human" } else { "agent" };
    let hash = digest(
        &serde_json::to_vec(&("window_input", actor, version, window, event))
            .map_err(|e| e.to_string())?,
    );
    if let Some(reply) = b.db.replay(s, op, &hash)? {
        return Ok(reply);
    }
    s.admit(actor, version)?;
    let link = graphical(&b, &s.session)?;
    link.validate(window, event)?;
    if human {
        b.db.invalidate_offer(&s.session)?;
    }
    b.db.begin(&s.session, op, &hash)?;
    drop(b);
    let result = link.input(version, actor, window, event);
    let mut b = shared.lock().unwrap();
    let current = b.db.get(&s.session)?;
    if current.expires <= now() || current.phase != "ready" {
        return Err("Workspace access ended before the input result arrived.".into());
    }
    match result {
        Ok(reply) => {
            let reply = b.db.finish(&s.session, op, reply, human)?;
            if !human && current.deadlines.closed() {
                return Err("Run stopped during input.".into());
            }
            Ok(reply)
        }
        Err(e) => {
            lost(&mut b, &s.session, &e)?;
            Err(format!("Input outcome unknown: {e}"))
        }
    }
}

fn execute(
    shared: &Shared,
    mut b: std::sync::MutexGuard<'_, Broker>,
    s: Session,
    op: &str,
    version: i64,
    mut job: Job,
    human: bool,
) -> Result<Value> {
    // Owner Run command and Deep Agents normally send a shell string. Only
    // translate a simple, literal match. Never parse or expand shell syntax.
    if s.profile=="approved_https" && let [sh, flag, text]=job.argv.as_slice()
        && sh=="/bin/sh" && flag=="-c"
        && text.bytes().all(|b|b.is_ascii_alphanumeric() || b" ._/@+-".contains(&b))
        && let Some(t)=s.policy.outbound.as_ref().and_then(|r|r.tools.iter().find(|t| t.argv.join(" ")==*text))
    {
        job.argv=t.argv.clone();
    }
    if job.timeout > s.policy.max_command_seconds {
        return Err(format!(
            "The paired policy limits commands to {} seconds.",
            s.policy.max_command_seconds
        ));
    }
    let actor = if human { "human" } else { "agent" };
    let fingerprint =
        digest(&serde_json::to_vec(&(actor, &job, version)).map_err(|e| e.to_string())?);
    if let Some(reply) = b.db.replay(&s, op, &fingerprint)? {
        if job.stream {
            return output::replay(&s, version, op, &reply);
        }
        return Ok(reply);
    }
    s.admit(actor, version)?;
    if !human && b.db.canceled(&s.session, op, version)? {
        return Ok(
            json!({"operation":op,"outcome":"canceled","exit_code":null,"stdout":"","stderr":""}),
        );
    }
    let worker = b
        .workers
        .get(&s.session)
        .ok_or("Workspace VM unavailable.")?
        .clone();
    if s.profile=="approved_https" && s.policy.outbound.as_ref().is_some_and(|r|r.tools.iter().any(|t|t.argv==job.argv))
        && job.grant.is_some() {
        return Err("Use the configured tool without a separate network grant.".into());
    }
    let network = job
        .grant
        .as_deref()
        .map(|id| b.db.authorized_network(&s, id, op))
        .transpose()?;
    if human {
        b.db.invalidate_offer(&s.session)?;
    }
    let stream = job.stream.then(|| output::Stream::new(version)).transpose()?;
    b.db.begin(&s.session, op, &fingerprint)?;
    let submit = worker.issue(&WorkerRequest::Execute {
        operation: op.to_owned(),
        job,
        network,
    });
    if let Some(stream) = stream {
        return output::start(shared, b, worker, &s.session, op, stream, submit);
    }
    drop(b);
    let result = submit.and_then(|_| worker.receive());
    finish_command(&mut shared.lock().unwrap(), &s.session, op, result, human)
}

fn finish_command(
    b: &mut Broker,
    session: &str,
    op: &str,
    result: Result<Value>,
    human: bool,
) -> Result<Value> {
    let current = b.db.get(session)?;
    if current.expires <= now() || current.phase != "ready" {
        return Err("Workspace access ended before the result was delivered.".into());
    }
    match result.and_then(|reply| b.db.finish(session, op, reply, human)) {
        Ok(_) if !human && current.deadlines.closed() => {
            Err("Run stopped before command output could be delivered.".into())
        }
        Ok(reply) => Ok(reply),
        Err(e) => {
            lost(b, session, &e)?;
            Err(format!("Operation outcome unknown: {e}"))
        }
    }
}

pub(crate) fn activity() -> Result<Vec<Session>> {
    SERVICE
        .get()
        .ok_or("Workspace service unavailable.")?
        .lock()
        .unwrap()
        .db
        .activity()
}
pub(crate) fn linked_activity(url: &str) -> Result<Session> {
    SERVICE
        .get()
        .ok_or(links::UNAVAILABLE)?
        .lock()
        .unwrap()
        .db
        .resolve_link(url)
}
pub(crate) fn library_workspaces() -> Result<Vec<Session>> {
    SERVICE.get().ok_or("Workspace service unavailable.")?.lock().unwrap().db.library_activity(false)
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceShortcut {
    pub session: String,
    pub run: String,
    pub title: String,
    pub origin: String,
}

pub(crate) fn workspace_shortcuts() -> Result<Vec<WorkspaceShortcut>> {
    let service = SERVICE.get().ok_or("Workspace service unavailable.")?;
    service.lock().unwrap().db.workspace_shortcuts()
}

pub(crate) fn library_session(id: &str) -> Result<Session> {
    SERVICE.get().ok_or("Workspace service unavailable.")?.lock().unwrap().db.get(id)
}
pub(crate) fn attention_items() -> Result<Vec<AttentionItem>> {
    let service = SERVICE.get().ok_or("Workspace service unavailable.")?;
    service.lock().unwrap().db.attention_items()
}

pub(crate) fn poll_attention() -> Result<(Vec<AttentionItem>, bool)> {
    let service = SERVICE.get().ok_or("Workspace service unavailable.")?;
    let mut broker = service.lock().unwrap();
    let items = broker.db.attention_items()?;
    if items == broker.last_polled_attention {
        return Ok((items, false));
    }
    // The journal deduplicates across restarts. Avoid opening a write transaction
    // on every menu refresh while the same requests are still waiting.
    let notify = !items.is_empty() && broker.db.claim_notifications(&items)?;
    broker.last_polled_attention.clone_from(&items);
    Ok((items, notify))
}

/// Owner-only overview. Exclude expired / revoked shortcuts even before reconciliation.
pub(crate) fn workspace_index() -> Result<Vec<Session>> {
    let service = SERVICE.get().ok_or("Workspace service unavailable.")?.lock().unwrap();
    let current: std::collections::HashSet<_> = service.db.workspace_shortcuts()?.into_iter()
        .map(|s| (s.session, s.run)).collect();
    if current.is_empty() { return Ok(Vec::new()); }
    let mut rows = service.db.library_activity(false)?;
    rows.retain(|s| current.contains(&(s.session.clone(), s.run.clone())));
    Ok(rows)
}

pub(crate) fn activity_snapshot(history: bool) -> Result<(Vec<Session>, Vec<disposable::Call>)> {
    let b = SERVICE
        .get()
        .ok_or("Workspace service unavailable.")?
        .lock()
        .unwrap();
    Ok((b.db.library_activity(history)?, b.db.calls()?))
}
/// Reconstruct the effective setup only. Never read a client key or follow a
/// user-supplied path. The project-scoped MCP interface uses visible_limits.
pub(crate) fn definition(pin: &str) -> Result<(String, super::WorkspacePolicy, Option<String>)> {
    let db = Journal::read_clients(&root())?;
    for row in db.clients()? {
        let (Some(client), Some(project))=(row["client"].as_str(),row["project"].as_str()) else {continue};
        if row["revoked"]==false && workspace_id(client,project,None)==pin {
            return Ok((project.into(),db.client_policy(client)?,row["baseline"].as_str().map(String::from)));
        }
    }
    Err("Select a current workspace or saved template.".into())
}

pub(crate) fn connections() -> Result<Vec<Value>> {
    let b = SERVICE
        .get()
        .ok_or("Workspace service unavailable.")?
        .lock()
        .unwrap();
    let mut clients = b.db.clients()?;
    for client in &mut clients {
        let id = client["client"].as_str().ok_or("Invalid client record.")?;
        let file = root().join("clients").join(format!("{id}.key"));
        if file.is_file() && client["revoked"] == false {
            client["client_key"] = json!(file);
        }
    }
    Ok(clients)
}

pub(crate) fn browser_installed() -> bool {
    super::browser::installed()
}
pub(crate) fn install_browser(path: &Path) -> Result<()> {
    super::browser::install(path)
}
pub(crate) fn human(command: OwnerCommand) -> Result<Value> {
    owner(
        SERVICE.get().ok_or("Workspace service unavailable.")?,
        command,
    )
}
pub(crate) fn review_available(session: &str, version: i64) -> bool {
    SERVICE.get().is_some_and(|shared| {
        shared
            .lock()
            .unwrap()
            .db
            .get(session)
            .and_then(|s| s.admit("human", version))
            .is_ok()
    })
}
pub(crate) fn captured_review_available(session: &str, version: i64, review: &Value) -> bool {
    let Some(digest) = review["review"].as_str() else { return false; };
    SERVICE.get().is_some_and(|shared| {
        shared.lock().unwrap().db.capture(session,version,digest)
            .is_ok_and(|side| side["review"]["capture"] == review["capture"])
    })
}
fn owner(shared: &Shared, command: OwnerCommand) -> Result<Value> {
    let mut b = shared.lock().unwrap();
    enforce_runs(&mut b)?;
    match command {
        OwnerCommand::Keep { session, version } => {
            let s = b.db.get(&session)?;
            if s.version != version {
                return Err("Refresh before keeping this workspace.".into());
            }
            b.db.retain(&s, true)?;
            fence_changed(&mut b, &s)?;
            Ok(json!(b.db.get(&session)?))
        }
        OwnerCommand::Extend {
            session,
            version,
            seconds,
        } => {
            let s = b.db.get(&session)?;
            if s.version != version {
                return Err("Refresh before extending this workspace.".into());
            }
            b.db.extend(&s, seconds)?;
            fence_changed(&mut b, &s)?;
            Ok(json!(b.db.get(&session)?))
        }
        OwnerCommand::Lifecycle { session, version, request_id, operation } => {
            let s = b.db.get(&session)?;
            lifecycle::request(shared, b, s, operation, &request_id, version, "owner")
        }
        OwnerCommand::ParkingStorage { gib } => b.db.storage(gib),
        OwnerCommand::CreateCopies {
            request_id,
            client,
            names,
            ttl_seconds,
            from_baseline_of,
        } => {
            let copies = b.db.create_copies(
                &request_id,
                &client,
                &names,
                ttl_seconds,
                from_baseline_of.as_ref(),
            )?;
            // Creation is committed. The sweeper admits these copies; a later
            // scheduling failure must not disguise a successful creation.
            Ok(json!(copies))
        }
        OwnerCommand::Offer {
            session,
            version,
            conversation,
            seconds,
        } => {
            let s = b.db.get(&session)?;
            b.db.offer(&s, version, &conversation, seconds)
        }
        OwnerCommand::CancelOffer { session, version } => {
            let s = b.db.get(&session)?;
            s.admit("human", version)?;
            b.db.invalidate_offer(&session)?;
            Ok(json!(b.db.get(&session)?))
        }
        OwnerCommand::ResolveLink { url } => Ok(json!(b.db.resolve_link(&url)?)),
        OwnerCommand::WindowObserve {
            session,
            version,
            after,
            image,
        } => {
            let s = b.db.get(&session)?;
            observe_window(shared, b, &s, version, after, image, true)
        }
        OwnerCommand::WindowInput {
            session,
            version,
            operation,
            window,
            event,
        } => {
            let s = b.db.get(&session)?;
            input_window(shared, b, &s, version, &operation, window, &event, true)
        }
        OwnerCommand::AccessHistory {session}=>b.db.access_history(&session),
        OwnerCommand::Attention => Ok(json!(b.db.attention_items()?)),
        OwnerCommand::AcknowledgeReview {session,run,review_revision} => {
            b.db.acknowledge_review(&session,&run,review_revision)?;
            Ok(json!({"acknowledged":true}))
        }
        OwnerCommand::Activity {
            include_disposable: true,
        } => Ok(json!({
            "workspaces": b.db.activity()?, "disposable": b.db.calls()?
        })),
        OwnerCommand::Activity {
            include_disposable: false,
        } => Ok(json!(b.db.activity()?)),
        OwnerCommand::Capacity { limits } => {
            // The regular sweep admits waiting work. Return the atomic settings
            // result without reporting a later admission failure as a failed save.
            super::capacity::configure(&vms_root().join(".sandboxes"), limits)
        }
        OwnerCommand::StopDisposable { invocation_id } => {
            b.db.stop_call(&invocation_id)?;
            Ok(json!({"stop_requested":true}))
        }
        OwnerCommand::NetworkDecision {
            session,
            version,
            request,
            decision,
        } => {
            let s = b.db.get(&session)?;
            b.db.decide_network(&s, version, &request, &decision)
        }
        OwnerCommand::Compare {
            left,
            left_version,
            right,
            right_version,
        } => {
            drop(b);
            comparison::capture(shared, &left, left_version, &right, right_version)
        }
        OwnerCommand::Finalize {
            session,
            version,
            capture,
            review,
            retention_seconds,
        } => {
            let mut result =
                b.db.finalize(&session, version, &capture, &review, retention_seconds)?;
            // The durable result and revoked VM access are already committed. Report
            // that success even if disk cleanup must be retried by the sweeper.
            if let Some(worker) = b.workers.remove(&session) {
                worker.kill();
            }
            result["cleanup_pending"] = json!(match cleanup(&b, &session) {
                Ok(cleaned) => !cleaned,
                Err(error) => {
                    eprintln!("Finalized workspace cleanup: {error}");
                    true
                }
            });
            Ok(result)
        }
        OwnerCommand::SavedResults => Ok(json!(b.db.saved_results()?)),
        OwnerCommand::SavedResult { result } => b.db.saved_result(&result),
        OwnerCommand::DeleteResult { result } => b.db.delete_result(&result),
        OwnerCommand::CompareSaved { left, right } => {
            let a = b.db.saved_result(&left)?;
            let z = b.db.saved_result(&right)?;
            let x = &a["workspace"];
            let y = &z["workspace"];
            if left == right
                || x["session"] == y["session"]
                || x["client"] != y["client"]
                || x["project"] != y["project"]
                || !x["baseline"].is_string()
                || x["baseline"] != y["baseline"]
            {
                return Err("Choose distinct saved copies of the same approved project for the same harness.".into());
            }
            Ok(json!({"baseline":x["baseline"],"complete":true,"left":a,"right":z}))
        }
        OwnerCommand::ExportResult {
            result,
            review,
            path,
        } => {
            let side = b.db.saved_result(&result)?;
            if side["review"]["review"] != review {
                return Err("This patch differs from the selected review.".into());
            }
            let data = side["review"]["patch"]
                .as_str()
                .ok_or("Invalid stored patch.")?
                .as_bytes()
                .to_vec();
            if digest(&data) != review {
                return Err("Stored patch checksum does not match.".into());
            }
            drop(b);
            let staged = super::projects::review::stage(&path, &data)?;
            let broker = shared.lock().unwrap();
            broker
                .db
                .commit_result_export(&result, &review, &staged, &path)?;
            Ok(json!({"result":result,"review":review,"bytes":data.len(),"path":path}))
        }
        OwnerCommand::RecoverReview { session, version } => {
            drop(b);
            recovery::capture(shared,&session,version)
        }
        OwnerCommand::Review { session, version } => {
            let current = b.db.get(&session)?;
            let baseline = current.baseline.clone();
            let mut side = json!({"workspace":current.review_provenance(),"last_harness_result":b.db.latest_harness_result(&session)?,"capture_started":now()});
            let operation = format!("review-{}", unique()?);
            let job = Job {
                argv: vec![
                    "python3".into(),
                    "-I".into(),
                    "-c".into(),
                    include_str!("../../guest/sandbox/export_project.py").into(),
                ],
                timeout: 30.min(current.policy.max_command_seconds),
                stream: false,
                grant: None,
            };
            let captured = execute(shared, b, current, &operation, version, job, true)?;
            if captured["exit_code"] != 0 {
                return Err(format!(
                    "Could not collect workspace files: {}",
                    captured["stderr"].as_str().unwrap_or("")
                ));
            }
            let changes = super::projects::review::build(
                baseline.as_deref(),
                captured["stdout"]
                    .as_str()
                    .ok_or("Incomplete workspace archive.")?,
            )?;
            let b = shared.lock().unwrap();
            b.db.get(&session)?.admit("human", version)?;
            let review = json!({"capture":unique()?,"review":digest(&changes.patch),"files":changes.paths,"patch":String::from_utf8_lossy(&changes.patch),"bytes":changes.patch.len(),"captured_at":now(),"last_harness_result":side["last_harness_result"]});
            side["capture_finished"] = json!(now());
            side["review"] = review.clone();
            b.db.save_capture(&session, &side)?;
            Ok(review)
        }
        OwnerCommand::Export {
            session,
            version,
            review,
            path,
        } => {
            let side = b.db.capture(&session, version, &review)?;
            let data = side["review"]["patch"]
                .as_str()
                .ok_or("Invalid captured patch.")?
                .as_bytes()
                .to_vec();
            if digest(&data) != review {
                return Err("Captured patch checksum does not match.".into());
            }
            drop(b);
            let staged = super::projects::review::stage(&path, &data)?;
            let broker = shared.lock().unwrap();
            broker.db.commit_capture_export(&session, version, &review, &staged, &path)?;
            Ok(json!({"review":review,"bytes":data.len(),"path":path}))
        }
        OwnerCommand::Take { session, version } => {
            let s = b.db.get(&session)?;
            if let Some(op) = &s.active {
                b.db.start_take(&s, version)?;
                fence_changed(&mut b, &s)?;
                let result = b
                    .workers
                    .get(&session)
                    .ok_or("Workspace unavailable.")?
                    .issue(&WorkerRequest::Cancel {
                        operation: op.clone(),
                    });
                if let Err(e) = result {
                    lost(&mut b, &session, &e)?;
                    return Err(e);
                }
                Ok(json!(b.db.get(&session)?))
            } else {
                let reply = b.db.transfer(&s, "human", version, "")?;
                fence_changed(&mut b, &s)?;
                Ok(reply)
            }
        }
        OwnerCommand::Return {
            session,
            version,
            note,
        } => {
            let s = b.db.get(&session)?;
            let reply = b.db.transfer(&s, "agent", version, &note)?;
            fence_changed(&mut b, &s)?;
            Ok(reply)
        }
        OwnerCommand::Decline {
            session,
            version,
            note,
        } => {
            let s = b.db.get(&session)?;
            let reply = b.db.transfer(&s, "decline", version, &note)?;
            fence_changed(&mut b, &s)?;
            Ok(reply)
        }
        OwnerCommand::End { session, version } => {
            let s = b.db.get(&session)?;
            if version != s.version {
                return Err("Refresh before ending this run.".into());
            }
            terminate(&mut b, &session, "ended")?;
            Ok(json!(b.db.get(&session)?))
        }
        OwnerCommand::Revoke { client } => {
            let ids = b.db.revoke(&client)?;
            for id in ids {
                terminate(&mut b, &id, "ended")?;
            }
            Ok(json!({"revoked":client}))
        }
        OwnerCommand::Exec {
            session,
            version,
            operation,
            argv,
            timeout,
        } => {
            name(&operation)?;
            let job = Job {
                argv,
                timeout,
                stream: false,
                grant: None,
            };
            validate_job(&job)?;
            let s = b.db.get(&session)?;
            execute(shared, b, s, &operation, version, job, true)
        }
    }
}

fn exchange_request(token: &str, request: Request) -> Result<Vec<u8>> {
    let mut stream = UnixStream::connect(root().join("broker.sock"))
        .map_err(|e| format!("Workspace library unavailable: {e}"))?;
    send(
        &mut stream,
        &Envelope {
            token: token.trim().into(),
            request,
        },
    )?;
    frame(&mut BufReader::new(stream), REPLY_LIMIT)
}

fn call(token: &str, request: Request) -> Result<()> {
    let reply = exchange_request(token, request)?;
    println!(
        "{}",
        std::str::from_utf8(&reply).map_err(|e| e.to_string())?
    );
    let response: Value = serde_json::from_slice(&reply).map_err(|e| e.to_string())?;
    if response["ok"] != true {
        return Err(response["error"]
            .as_str()
            .unwrap_or("Request failed")
            .into());
    }
    Ok(())
}

fn pair_client(
    source: Option<&(super::templates::definitions::Pin, super::templates::manifest::Manifest)>,
    id: &str,
    label: &str,
    project: &str,
    file: &Path,
    baseline: Option<&str>,
    policy: &super::WorkspacePolicy,
) -> Result<Value> {
    policy.validate()?;
    super::templates::check_launch(policy, baseline)?;
    if let Some(id) = baseline {
        super::projects::checked_path(id)?;
    }
    name(label)?;
    name(project)?;
    if !root().is_dir() {
        return Err("Open the DeskVM library before pairing.".into());
    }
    // A grant is a frozen projection of the reviewed document. Editing the
    // workspace later must never widen a key that has already been issued.
    use super::templates::{definitions, manifest::Manifest};
    let alias=workspace_id(id,project,None);
    let (key,mut document)=if let Some((pin,m))=source {
        if definitions::get(&pin.id)?.map(|(p,_)|p).as_ref()!=Some(pin) ||
           definitions::revision(m)?!=pin.revision {
            return Err("The workspace changed. Review it again.".into());
        }
        (pin.id.clone(),m.clone())
    } else if let Some(t)=&policy.template {
        let m=Manifest::saved(&t.version,Some(&t.profile))?;
        let revision=definitions::revision(&m)?;
        let key=definitions::bound(&t.version)?.filter(|p|p.revision==revision)
            .map(|p|p.id).unwrap_or_else(||alias.clone());
        (key,m)
    }else{
        (alias.clone(), Manifest::policy(project,policy))
    };
    document.values.baseline=baseline.map(str::to_owned);
    let mut effective=document.project_target()?;
    effective.template=policy.template.clone();
    if json!(&effective)!=json!(policy) {return Err("The reviewed policy differs from the workspace manifest.".into());}
    let policy=&effective;
    if let Some((pin,_))=source && pin.revision!=definitions::revision(&document)? {
        // The owner just selected and reviewed the project. Use the captured
        // file identity, never a local path or an unapproved future checkout.
        definitions::save(&key,&document,&pin.revision)?;
    }
    definitions::link(&alias,&key,&document)?;
    let token = unique()? + &unique()?;
    let db = Journal::open(&root())?;
    let mut keyfile = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(file)
        .map_err(|e| e.to_string())?;
    let saved = writeln!(keyfile, "{token}")
        .and_then(|_| keyfile.sync_all())
        .map_err(|e| e.to_string())
        .and_then(|_| db.pair(id, label, project, &token, baseline, policy));
    if let Err(e) = saved {
        let _ = fs::remove_file(file);
        return Err(e);
    }
    let profiles: &[&str] = if policy.outbound.is_some() {
        &["offline", "approved_https"]
    } else {
        &["offline"]
    };
    Ok(
        json!({"client":id,"project":project,"baseline":baseline,"profile":"offline",
               "available_profiles":profiles,"policy":policy}),
    )
}

pub(crate) fn pair_local(
    source: Option<&(super::templates::definitions::Pin, super::templates::manifest::Manifest)>,
    label: &str,
    project: &str,
    baseline: &str,
    policy: &super::WorkspacePolicy,
) -> Result<Value> {
    let directory = root().join("clients");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(|e| e.to_string())?;
    let id = unique()?;
    let file = directory.join(format!("{id}.key"));
    // Store only the token digest in the journal. The owner UI can rediscover
    // this private key path by client identity after an application restart.
    let mut result = pair_client(source, &id, label, project, &file, Some(baseline), policy)?;
    result["client_key"] = json!(file);
    Ok(result)
}

pub(super) fn pair(
    label: &str,
    project: &str,
    file: &str,
    baseline: Option<&str>,
    policy: &super::WorkspacePolicy,
) -> Result<()> {
    println!(
        "{}",
        pair_client(
            None, &unique()?,
            label,
            project,
            Path::new(file),
            baseline,
            policy
        )?
    );
    Ok(())
}

fn cli_input<T: serde::de::DeserializeOwned>() -> Result<T> {
    let mut data = Vec::new();
    use io::Read;
    io::stdin()
        .lock()
        .take(REQUEST_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > REQUEST_LIMIT {
        return Err("Workspace message exceeds the size limit.".into());
    }
    serde_json::from_slice(&data).map_err(|e| e.to_string())
}

pub(crate) fn cli(args: &[String]) -> Result<()> {
    match args {
        [cmd,session,version,key] if cmd == "recover-worker" => recovery::worker(session,version,key).inspect_err(|e| {
            let _ = send(&mut io::stdout().lock(),&json!({"error":e}));
        }),
        [cmd,mode,directory,baseline,kind] if cmd == "probe-parking" => parking_probe::run(mode,Path::new(directory),baseline,kind),
        [cmd,file] if cmd == "install-browser-runtime" => super::browser::install(Path::new(file)),
        [cmd, rest @ ..] if cmd == "template" => super::templates::cli(rest),
        [cmd, id] if cmd == "worker" => worker(id).inspect_err(|e| {
            let _ = send(&mut io::stdout().lock(), &json!({"error":e}));
        }),
        [cmd, label, project, file] if cmd == "pair" => pair(label,project,file,None,&Default::default()),
        [cmd,label,project,file,baseline] if cmd=="pair"=>pair(label,project,file,if baseline=="-"{None}else{Some(baseline)},&Default::default()),
        [cmd,label,project,file,base,config] if cmd=="pair"=>{
            let policy: super::WorkspacePolicy=serde_json::from_slice(&fs::read(config).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
            if policy.template.is_some() {
                return Err("Use workspace template pair to connect a reviewed template.".into());
            }
            let baseline=if base=="-"{None}else{Some(base.as_str())};
            pair(label,project,file,baseline,&policy)
        }
        [cmd, project, file] if cmd == "profile" => {
            let token = fs::read_to_string(file).map_err(|e| e.to_string())?;
            call(&token, Request::WorkspaceProfile { project: project.clone() })
        }
        [cmd, file] if cmd == "call" => {
            let token = fs::read_to_string(file).map_err(|e|e.to_string())?;
            call(&token,cli_input()?)
        }
        [cmd] if cmd == "owner" => {
            let token = fs::read_to_string(root().join("owner.key")).map_err(|e|e.to_string())?;
            call(&token,Request::Owner{command:cli_input()?})
        }
        _ => Err("usage: deskvm workspace pair CLIENT PROJECT NEW_KEY_FILE [BASELINE|- [POLICY_JSON]] | profile PROJECT KEY_FILE | call KEY_FILE | owner (JSON request on stdin)".into())
    }
}
