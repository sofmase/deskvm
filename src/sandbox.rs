//! Offline Debian VM execution shared by disposable commands and retained workspaces.
mod browser;
mod checkpoint;
mod guest_io;
use guest_io::{Admission, exchange};
mod policy;
pub(crate) mod prepared;
pub(super) mod projects;
mod startup;
pub(crate) mod templates;
pub(crate) mod tool;
pub(crate) use policy::{WorkspacePolicy, LOCAL_VAULT};
use sessions::disposable;
pub(super) mod sessions;
use super::*;
use objc2_foundation::{NSDate, NSRunLoop};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PORT: u32 = 7101;
const MAX_REQUEST: usize = 128 * 1024;
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
const HELP: &str = "usage: deskvm sandbox run [--light] [--json] [--cancel-on-stdin-close] [--client-key FILE [--conversation ID] [--call-id ID]] [--timeout SECONDS] -- PROGRAM [ARG ...]";
// The isolated worker runs one VM. Its stdin reader can request activation
// while the VZ thread is servicing a long-running command.
static OPEN_BROWSER: AtomicBool = AtomicBool::new(false);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupted(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

mod capacity;
pub(crate) use capacity::Limits;
use capacity::Slot;

fn seed(
    dir: &Path,
    mac: &str,
    baseline: Option<&str>,
    policy: &WorkspacePolicy,
    outbound: bool,
) -> Result<(), String> {
    let seed = dir.join("seed");
    fs::create_dir(&seed).map_err(|e| e.to_string())?;
    if let Some(id) = baseline {
        fs::hard_link(projects::checked_path(id)?, seed.join("baseline.gz"))
            .map_err(|e| e.to_string())?;
    }
    let mut data = String::from(
        "#cloud-config\nusers:\n  - name: deskvm-runner\n    lock_passwd: true\n    shell: /bin/sh\n",
    );
    if policy.browser {
        data.push_str("  - name: deskvm-screen\n    lock_passwd: true\n    shell: /bin/sh\n");
    }
    data.push_str("ssh_pwauth: false\ndisable_root: true\nwrite_files:\n");
    if policy.browser {
        browser::write_seed(
            &seed,
            &mut data,
            policy
                .template
                .as_ref()
                .and_then(|t| t.browser_sha256.as_deref()),
        )?;
    }
    for (file, contents) in [
        (
            "/usr/local/lib/deskvm/import_project.py",
            include_str!("../guest/sandbox/import_project.py"),
        ),
        (
            "/usr/local/lib/deskvm/runner.py",
            include_str!("../guest/sandbox/runner.py"),
        ),
        (
            "/etc/systemd/system/deskvm-run.socket",
            include_str!("../guest/sandbox/deskvm-run.socket"),
        ),
        (
            "/etc/systemd/system/deskvm-run@.service",
            include_str!("../guest/sandbox/deskvm-run@.service"),
        ),
    ] {
        data.push_str(&format!(
            "  - path: {file}\n    permissions: '0644'\n    content: |\n{}",
            crate::indent(contents)
        ));
    }
    if outbound {
        for (path, mode, contents) in [
            (
                "/usr/local/lib/deskvm/deskvm_channel.py",
                "0644",
                include_str!("../guest/personal-vault/channel.py"),
            ),
            (
                "/usr/local/lib/deskvm/brokered_command.py",
                "0644",
                include_str!("../guest/sandbox/brokered_command.py"),
            ),
            (
                "/usr/local/lib/deskvm/direct_command.py",
                "0644",
                include_str!("../guest/sandbox/direct_command.py"),
            ),
            (
                "/usr/local/lib/deskvm/tool_bridge.py",
                "0644",
                include_str!("../guest/sandbox/tool_bridge.py"),
            ),
            (
                "/usr/local/bin/deskvm-get",
                "0755",
                include_str!("../guest/sandbox/deskvm-get.py"),
            ),
            (
                "/usr/local/lib/deskvm/network_relay.py",
                "0644",
                include_str!("../guest/sandbox/network_relay.py"),
            ),
            (
                "/etc/systemd/system/deskvm-https.socket",
                "0644",
                include_str!("../guest/sandbox/deskvm-https.socket"),
            ),
            (
                "/etc/systemd/system/deskvm-https@.service",
                "0644",
                include_str!("../guest/sandbox/deskvm-https@.service"),
            ),
        ] {
            data.push_str(&format!(
                "  - path: {path}\n    permissions: '{mode}'\n    content: |\n{}",
                crate::indent(contents)
            ));
        }
    }
    let route = policy
        .outbound
        .as_ref()
        .filter(|r| outbound && !r.tools.is_empty());
    if let Some(r) = route
        && r.tools.iter().any(|t| !t.connect.is_empty())
        && !r.trusted_ca.is_empty()
    {
        let pem = r.trusted_ca.trim();
        if !pem.starts_with("-----BEGIN CERTIFICATE-----")
            || !pem.ends_with("-----END CERTIFICATE-----")
            || pem.contains("PRIVATE KEY")
        {
            return Err("Direct requires a public CA certificate.".into());
        }
        data.push_str(&format!(
            "  - path: /etc/deskvm-tool-ca.pem\n    permissions: '0444'\n    content: |\n{}",
            crate::indent(&format!("{pem}\n"))
        ));
    }
    let tools = route.map(|r| r.tools.as_slice()).unwrap_or_default();
    // Only alias names needed for the authenticated envelope context.
    let mut direct_aliases = std::collections::BTreeMap::new();
    if let Some(r) = route {
        for d in tools.iter().flat_map(|t| &t.direct) {
            let alias = r
                .resolve_resource(&d.resource)?
                .rsplit('/')
                .next()
                .ok_or("Missing resource alias.")?;
            direct_aliases.insert(&d.resource, alias);
        }
    }
    let encoded = serde_json::to_string(&serde_json::json!({"read_only":policy.read_only,"env":policy.env,"tools":tools,"direct_aliases":direct_aliases}))
        .map_err(|e| e.to_string())?;
    data.push_str(&format!("  - path: /etc/deskvm-workspace-policy.json\n    permissions: '0444'\n    content: |\n      {encoded}\n"));
    data.push_str("runcmd:\n  - [install, -d, -m, '0700', -o, deskvm-runner, -g, deskvm-runner, /workspace]\n");
    if let Some(r) = route {
        data.push_str("  - [mkdir, -p, /run/deskvm-source]\n  - [mount, -t, iso9660, -o, 'ro,nodev,nosuid,noexec', /dev/vdb, /run/deskvm-source]\n");
        data.push_str(&tool::seed(&seed, r)?);
        data.push_str("  - [umount, /run/deskvm-source]\n");
    }
    if let Some(id) = baseline {
        data.push_str("  - [mkdir, -p, /run/deskvm-source]\n  - [mount, -t, iso9660, -o, 'ro,nodev,nosuid,noexec', /dev/vdb, /run/deskvm-source]\n  - [install, -m, '0444', /run/deskvm-source/baseline.gz, /run/deskvm-import.gz]\n  - [umount, /run/deskvm-source]\n");
        // Only root can create the readiness marker. The digest is validated
        // before insertion and the extractor always runs as the workspace user.
        data.push_str(&format!("  - [sh, -ec, 'runuser -u deskvm-runner -- /usr/bin/python3 -I /usr/local/lib/deskvm/import_project.py {id} && touch /run/deskvm-import-ready']\n"));
    }
    data.push_str(
        "  - [systemctl, daemon-reload]\n  - [systemctl, enable, --now, deskvm-run.socket]\n",
    );
    if outbound {
        data.push_str("  - [systemctl, enable, --now, deskvm-https.socket]\n");
    }
    if policy.browser {
        data.push_str("  - [/usr/local/lib/deskvm/browser-provision]\n");
    }
    let instance = getrandom::u64().map_err(|e| e.to_string())?;
    for (file, body) in [
        ("user-data", data),
        (
            "meta-data",
            format!("instance-id: deskvm-{instance:016x}\nlocal-hostname: deskvm-workspace\n"),
        ),
        (
            "network-config",
            format!(
                "version: 2\nethernets:\n  offline0:\n    match:\n      macaddress: '{mac}'\n    set-name: offline0\n    renderer: networkd\n    dhcp4: false\n    dhcp6: false\n    link-local: []\n    addresses: [192.0.2.1/32]\n"
            ),
        ),
    ] {
        fs::write(seed.join(file), body).map_err(|e| e.to_string())?;
    }
    crate::run(
        Command::new("hdiutil")
            .args([
                "makehybrid",
                "-quiet",
                "-iso",
                "-joliet",
                "-default-volume-name",
                "cidata",
                "-o",
            ])
            .arg(dir.join("seed.iso"))
            .arg(seed),
    )?;
    Ok(())
}

fn configuration(
    dir: &Path,
    mac: &str,
    policy: &WorkspacePolicy,
) -> Result<(Retained<VZVirtualMachineConfiguration>, UnixDatagram), String> {
    let conf = boot_configuration(dir, policy.cpus, policy.memory_gib)?;
    // Debian's cloud-init requires a configured carrier. The peer has no relay,
    // network stack, forwarding loop, or host listener. All frames stay in this pair.
    let (link, isolated_peer) = UnixDatagram::pair().map_err(|e| e.to_string())?;
    unsafe {
        let fd = NSFileHandle::initWithFileDescriptor_closeOnDealloc(
            NSFileHandle::alloc(),
            link.into_raw_fd(),
            true,
        );
        let attachment = VZFileHandleNetworkDeviceAttachment::initWithFileHandle(
            VZFileHandleNetworkDeviceAttachment::alloc(),
            &fd,
        );
        let net = VZVirtioNetworkDeviceConfiguration::new();
        let address =
            VZMACAddress::initWithString(VZMACAddress::alloc(), &ns(mac)).ok_or("invalid MAC")?;
        net.setMACAddress(&address);
        net.setAttachment(Some(&attachment));
        conf.setNetworkDevices(&NSArray::from_slice(&[
            &*net as &VZNetworkDeviceConfiguration
        ]));
        if policy.browser {
            let medium = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                VZDiskImageStorageDeviceAttachment::alloc(),
                &file_url(&dir.join("browser-runtime.iso")),
                true,
            )
            .map_err(|e| format!("Browser runtime: {}", e.localizedDescription()))?;
            let mut disks = conf.storageDevices().to_vec();
            disks.push(Retained::into_super(
                VZVirtioBlockDeviceConfiguration::initWithAttachment(
                    VZVirtioBlockDeviceConfiguration::alloc(),
                    &medium,
                ),
            ));
            conf.setStorageDevices(&NSArray::from_retained_slice(&disks));
            let gpu = VZVirtioGraphicsDeviceConfiguration::new();
            let scanout =
                VZVirtioGraphicsScanoutConfiguration::initWithWidthInPixels_heightInPixels(
                    VZVirtioGraphicsScanoutConfiguration::alloc(),
                    1024,
                    768,
                );
            gpu.setScanouts(&NSArray::from_slice(&[&*scanout]));
            conf.setGraphicsDevices(&NSArray::from_slice(&[
                &*gpu as &VZGraphicsDeviceConfiguration
            ]));
            let keyboard = VZUSBKeyboardConfiguration::new();
            conf.setKeyboards(&NSArray::from_slice(&[
                &*keyboard as &VZKeyboardConfiguration
            ]));
        }
        let vsock = VZVirtioSocketDeviceConfiguration::new();
        conf.setSocketDevices(&NSArray::from_slice(&[
            &*vsock as &VZSocketDeviceConfiguration
        ]));
        let entropy = VZVirtioEntropyDeviceConfiguration::new();
        conf.setEntropyDevices(&NSArray::from_slice(&[
            &*entropy as &VZEntropyDeviceConfiguration
        ]));
        conf.validateWithError()
            .map_err(|e| e.localizedDescription().to_string())?;
    }
    Ok((conf, isolated_peer))
}

fn pump(until: Instant) -> Result<(), String> {
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err("canceled".into());
    }
    if Instant::now() >= until {
        return Err("deadline exceeded".into());
    }
    let delay = NSDate::dateWithTimeIntervalSinceNow(0.025);
    NSRunLoop::mainRunLoop().runUntilDate(&delay);
    Ok(())
}

fn wait<T>(rx: &mpsc::Receiver<T>, until: Instant) -> Result<T, String> {
    loop {
        match rx.try_recv() {
            Ok(result) => return Ok(result),
            Err(mpsc::TryRecvError::Disconnected) => return Err("VM control channel closed".into()),
            Err(mpsc::TryRecvError::Empty) => pump(until)?,
        }
    }
}

fn connect(
    device: &VZVirtioSocketDevice,
    admission: &Admission,
) -> Result<Retained<VZVirtioSocketConnection>, guest_io::Failure> {
    loop {
        admission.check()?;
        let (tx, rx) = mpsc::channel();
        let connected = RcBlock::new(
            move |socket: *mut VZVirtioSocketConnection, _error: *mut NSError| {
                let _ = tx.send(unsafe { Retained::retain(socket) });
            },
        );
        unsafe { device.connectToPort_completionHandler(PORT, &connected) };
        let socket = loop {
            admission.check()?;
            match rx.try_recv() {
                Ok(socket) => break socket,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("VM control channel closed".into());
                }
                Err(mpsc::TryRecvError::Empty) => pump(admission.deadline)?,
            }
        };
        if let Some(socket) = socket {
            admission.check()?;
            return Ok(socket);
        }
        let retry = Instant::now() + Duration::from_millis(100);
        while Instant::now() < retry {
            admission.check()?;
            pump(admission.deadline)?;
        }
    }
}

#[derive(Clone, Copy)]
enum CommandOutput {
    Capture,
    Terminal,
    WorkerPipe,
}

struct GuestResult {
    connection_retries: u32,
    canceled: bool,
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl GuestResult {
    fn not_started(connection_retries: u32) -> Self {
        Self {
            code: 130,
            canceled: true,
            connection_retries,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }
}

struct Machine {
    vm: Retained<VZVirtualMachine>,
    device: Retained<VZVirtioSocketDevice>,
    _isolated_peer: UnixDatagram,
    park_error: Option<String>,
}

// A VZ lifecycle transition must settle even if the caller cancels. The owner can
// then stop a VM that finished starting before reporting its terminal outcome.
fn wait_for_vm_transition(
    ack: &mpsc::Receiver<Option<String>>,
    timeout: Duration,
    operation: &str,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        match ack.try_recv() {
            Ok(Some(error)) => return Err(error),
            Ok(None) => return Ok(()),
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(format!("VM {operation} channel closed"));
            }
            Err(mpsc::TryRecvError::Empty) if Instant::now() < deadline => {
                NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.025));
            }
            _ => return Err(format!("VM {operation} timed out")),
        }
    }
}

impl Machine {
    fn save_support(conf: &VZVirtualMachineConfiguration) -> Option<String> {
        if !conf.respondsToSelector(sel!(validateSaveRestoreSupportWithError:)) {
            return Some("This macOS version does not support workspace state saving.".into());
        }
        unsafe { conf.validateSaveRestoreSupportWithError() }
            .err()
            .map(|e| e.localizedDescription().to_string())
    }

    fn boot(dir: &Path, mac: &str, policy: &WorkspacePolicy) -> Result<Self, String> {
        Self::start(configuration(dir, mac, policy)?)
    }

    fn start(
        (conf, isolated_peer): (Retained<VZVirtualMachineConfiguration>, UnixDatagram),
    ) -> Result<Self, String> {
        let park_error = Self::save_support(&conf);
        let vm =
            unsafe { VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &conf) };
        let (tx, rx) = mpsc::channel();
        let started = RcBlock::new(move |e: *mut NSError| {
            let err = unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string());
            let _ = tx.send(err);
        });
        unsafe { vm.startWithCompletionHandler(&started) };
        wait_for_vm_transition(&rx, Duration::from_secs(90), "start")?;
        let devices = unsafe { vm.socketDevices() };
        let device = devices
            .firstObject()
            .and_then(|d| d.downcast::<VZVirtioSocketDevice>().ok())
            .ok_or("missing workspace vsock")?;
        Ok(Self {
            vm,
            device,
            _isolated_peer: isolated_peer,
            park_error,
        })
    }

    fn execute(
        &self,
        request: Vec<u8>,
        timeout: Duration,
        capture: bool,
    ) -> Result<GuestResult, String> {
        let output = if capture {
            CommandOutput::Capture
        } else {
            CommandOutput::Terminal
        };
        self.execute_cancelable(request, timeout, output, None)
    }

    fn poll_browser(&self) {
        if OPEN_BROWSER.swap(false, Ordering::AcqRel) {
            // The guest socket activates a fixed service on accept. No guest
            // command or user data crosses this channel. Only the graphical
            // handshake and an acknowledged fence confirm success.
            let wake = RcBlock::new(|_: *mut VZVirtioSocketConnection, _: *mut NSError| {});
            unsafe { self.device.connectToPort_completionHandler(7112, &wake) };
        }
    }

    fn execute_cancelable(
        &self,
        request: Vec<u8>,
        timeout: Duration,
        output: CommandOutput,
        cancel: Option<&std::sync::Arc<AtomicBool>>,
    ) -> Result<GuestResult, String> {
        let connect_until = Instant::now() + Duration::from_secs(90);
        let mut command_until = None;
        let mut connection_retries = 0;
        loop {
            let admission = Admission {
                deadline: command_until.unwrap_or(connect_until),
                cancel: cancel.cloned(),
            };
            let socket = match connect(&self.device, &admission) {
                Ok(socket) => socket,
                Err(error) if error.canceled_before_dispatch => {
                    return Ok(GuestResult::not_started(connection_retries));
                }
                Err(error) => return Err(error.to_string()),
            };
            let until = *command_until.get_or_insert_with(|| Instant::now() + timeout);
            let admission = Admission {
                deadline: until,
                cancel: cancel.cloned(),
            };
            let fd = unsafe { libc::dup(socket.fileDescriptor()) };
            if fd < 0 {
                return Err(io::Error::last_os_error().to_string());
            }
            let mut file = unsafe { File::from_raw_fd(fd) };
            let (tx, rx) = mpsc::channel();
            let sent = std::sync::Arc::new(AtomicBool::new(false));
            let writer = sent.clone();
            let request = request.clone();
            std::thread::spawn(move || {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let code = match output {
                    CommandOutput::Capture => exchange(
                        &mut file,
                        &request,
                        &mut stdout,
                        &mut stderr,
                        &writer,
                        &admission,
                    ),
                    CommandOutput::Terminal => exchange(
                        &mut file,
                        &request,
                        &mut io::stdout().lock(),
                        &mut io::stderr().lock(),
                        &writer,
                        &admission,
                    ),
                    CommandOutput::WorkerPipe => exchange(
                        &mut file,
                        &request,
                        &mut sessions::output::Pipe::Stdout,
                        &mut sessions::output::Pipe::Stderr,
                        &writer,
                        &admission,
                    ),
                };
                let _ = tx.send(code.map(|(code, canceled)| GuestResult {
                    code,
                    canceled,
                    connection_retries,
                    stdout,
                    stderr,
                }));
            });
            let mut cancel_deadline = None;
            let result = loop {
                self.poll_browser();
                match rx.try_recv() {
                    Ok(r) => break r,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return Err("Guest command connection closed".into());
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
                if cancel_deadline.is_none()
                    && cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
                    && sent.load(Ordering::Acquire)
                {
                    let byte = b'C';
                    if unsafe {
                        libc::send(
                            socket.fileDescriptor(),
                            &byte as *const u8 as *const _,
                            1,
                            libc::MSG_DONTWAIT,
                        )
                    } != 1
                    {
                        return Err("Could not confirm command cancellation".into());
                    }
                    cancel_deadline = Some(Instant::now() + Duration::from_secs(6));
                }
                pump(cancel_deadline.unwrap_or(until))?;
            };
            match result {
                Ok(result) => return Ok(result),
                Err(error) if error.canceled_before_dispatch => {
                    return Ok(GuestResult::not_started(connection_retries));
                }
                Err(error) if error.retry_connect && Instant::now() < until => {
                    // A completed guest service can still occupy MaxConnections=1
                    // until it exits. Only a close before the hello/request boundary
                    // is safe to retry. The separate `sent` flag is for cancellation;
                    // it must never authorize replay after a partial request write.
                    connection_retries += 1;
                    let retry = Instant::now() + Duration::from_millis(100);
                    while Instant::now() < retry {
                        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                            return Ok(GuestResult::not_started(connection_retries));
                        }
                        pump(until)?;
                    }
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    fn stop(&self) -> Result<(), String> {
        // Stopping the VM also terminates children that outlive the requested command.
        let (closed, ack) = mpsc::channel();
        let handler = RcBlock::new(move |e: *mut NSError| {
            let _ =
                closed.send(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe { self.vm.stopWithCompletionHandler(&handler) };
        wait_for_vm_transition(&ack, Duration::from_secs(5), "stop")
    }
}

pub(super) fn command(args: &[String]) -> Result<i32, String> {
    let Some(delimiter) = args.iter().position(|a| a == "--") else {
        return Err(HELP.into());
    };
    if args.first().map(String::as_str) != Some("run") || delimiter == 0 {
        return Err(HELP.into());
    }
    let mut options = args[1..delimiter].iter();
    let mut timeout = None;
    let mut capture = false;
    let mut cancel_on_close = false;
    let mut context = disposable::Context::default();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--json" => capture = true,
            "--light" => context.light = true,
            "--cancel-on-stdin-close" => cancel_on_close = true,
            "--client-key" | "--conversation" | "--call-id" => {
                let value = options.next().ok_or(HELP)?.as_str();
                match option.as_str() {
                    "--client-key" => context.key_file = Some(value),
                    "--conversation" => context.conversation = Some(value),
                    _ => context.call_id = Some(value),
                }
            }
            "--timeout" => {
                timeout = Some(
                    options
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|n| (1..=600).contains(n))
                        .ok_or("timeout must be 1 to 600 seconds")?,
                )
            }
            _ => return Err(HELP.into()),
        }
    }
    let argv = &args[delimiter + 1..];
    if argv.is_empty() || argv[0].is_empty() {
        return Err(HELP.into());
    }
    let request = argv.join("\0").into_bytes();
    if request.len() > MAX_REQUEST {
        return Err("command arguments exceed 128 KiB".into());
    }
    unsafe {
        libc::signal(libc::SIGINT, interrupted as *const () as libc::sighandler_t);
        libc::signal(
            libc::SIGTERM,
            interrupted as *const () as libc::sighandler_t,
        );
    }
    if cancel_on_close {
        std::thread::spawn(|| {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            INTERRUPTED.store(true, Ordering::Release);
        });
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| e.to_string())?;
    let invocation = format!("{:032x}", u128::from_be_bytes(random));
    let result = execute(
        request,
        timeout.map(Duration::from_secs),
        capture,
        &invocation,
        context,
    );
    if !capture {
        return result.map(|guest| guest.code);
    }
    use serde_json::json;
    let (status, report) = match result {
        Ok(guest) => (
            guest.code,
            json!({
                "invocation_id": invocation, "outcome": "exited", "exit_code": guest.code,
                "stdout": String::from_utf8_lossy(&guest.stdout), "stderr": String::from_utf8_lossy(&guest.stderr),
            }),
        ),
        Err(error) => (
            125,
            json!({"invocation_id": invocation, "outcome": "runtime_error", "error": error}),
        ),
    };
    serde_json::to_writer(io::stdout().lock(), &report).map_err(|e| e.to_string())?;
    println!();
    Ok(status)
}

fn execute(
    request: Vec<u8>,
    timeout: Option<Duration>,
    capture: bool,
    id: &str,
    context: disposable::Context<'_>,
) -> Result<GuestResult, String> {
    let (slot, call) = disposable::Recording::begin(id, context, timeout)?;
    let result = (|| {
        let _watch = call.watch()?;
        let policy = &call.policy;
        let mac = prepare(&slot.dir, None, policy, false)?;
        if INTERRUPTED.load(Ordering::Acquire) {
            return Err("canceled".into());
        }
        let machine = Machine::boot(&slot.dir, &mac, policy)?;
        let result = if INTERRUPTED.load(Ordering::Acquire) {
            Err("canceled".into())
        } else {
            call.running()
                .and_then(|_| machine.execute(request, call.timeout, capture))
        };
        machine.stop()?;
        result
    })();
    call.finish(&result)?;
    result
}

fn prepare(
    dir: &Path,
    baseline: Option<&str>,
    policy: &WorkspacePolicy,
    outbound: bool,
) -> Result<String, String> {
    prepare_traced(dir, baseline, policy, outbound, |_| {})
}

fn prepare_traced(
    dir: &Path,
    baseline: Option<&str>,
    policy: &WorkspacePolicy,
    outbound: bool,
    mut mark: impl FnMut(&'static str),
) -> Result<String, String> {
    let root = vms_root();
    let (image, size, sha) = if policy.browser {
        (
            debian::fetch_image(|m| eprintln!("{m}"))?,
            10 << 30,
            debian::desktop_image_sha256(),
        )
    } else {
        (
            debian::fetch_command_image(|m| eprintln!("{m}"))?,
            6 << 30,
            debian::command_image_sha256(),
        )
    };
    mark("image_available");
    let prepared_recipe = if prepared::enabled(policy, outbound) {
        Some(prepared::create(&image, sha, &dir.join("disk"), policy)?)
    } else {
        template_disk::create_pinned(
            &image,
            &root.join(".cache/template-disks-v1"),
            &dir.join("disk"),
            size,
            sha,
        )?;
        None
    };
    mark("disk_cloned");
    create_platform_identity(dir)?;
    let mac = random_mac();
    mark("identity_created");
    if let Some(recipe) = prepared_recipe {
        if policy.browser {
            browser::prepare_volume(
                Some(&dir.join("browser-runtime.iso")),
                policy
                    .template
                    .as_ref()
                    .and_then(|t| t.browser_sha256.as_deref()),
            )?;
        }
        prepared::launch_seed(dir, baseline, policy, &recipe)?;
    } else {
        seed(dir, &mac, baseline, policy, outbound)?;
    }
    mark("seed_created");
    Ok(mac)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn only_the_guest_receives_argv_and_response_preserves_streams_and_status() {
        let (host, mut guest) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            guest.write_all(b"H\x00\x00\x00\x0cdeskvm-run/1").unwrap();
            let mut length = [0; 4];
            guest.read_exact(&mut length).unwrap();
            let mut request = vec![0; u32::from_be_bytes(length) as usize];
            guest.read_exact(&mut request).unwrap();
            assert_eq!(request, b"echo\0a b\0");
            guest
                .write_all(b"O\x00\x00\x00\x03outE\x00\x00\x00\x03errX\x00\x00\x00\x01\x07")
                .unwrap();
        });
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut file = File::from(std::os::fd::OwnedFd::from(host));
        assert_eq!(
            exchange(
                &mut file,
                b"echo\0a b\0",
                &mut out,
                &mut err,
                &AtomicBool::new(false),
                &Admission {
                    deadline: Instant::now() + Duration::from_secs(5),
                    cancel: None
                }
            )
            .unwrap(),
            (7, false)
        );
        worker.join().unwrap();
        assert_eq!(out, b"out");
        assert_eq!(err, b"err");
    }

    #[test]
    fn oversized_guest_frame_fails_before_payload_allocation() {
        let (host, mut guest) = UnixStream::pair().unwrap();
        guest.write_all(b"O\xff\xff\xff\xff").unwrap();
        let mut file = File::from(std::os::fd::OwnedFd::from(host));
        assert_eq!(
            exchange(
                &mut file,
                b"date",
                &mut Vec::new(),
                &mut Vec::new(),
                &AtomicBool::new(false),
                &Admission {
                    deadline: Instant::now() + Duration::from_secs(5),
                    cancel: None
                }
            )
            .unwrap_err()
            .to_string(),
            "guest output limit exceeded"
        );
    }

    #[test]
    fn simultaneous_runs_never_claim_each_others_disks() {
        let root = std::env::temp_dir()
            .join(format!("deskvm-slot-{:016x}", getrandom::u64().unwrap()))
            .join(".sandboxes");
        let acquire = || {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(slot) = Slot::reserve(&root, 2, true).unwrap() {
                    break slot;
                }
                assert!(
                    Instant::now() < deadline,
                    "released reservation stayed occupied"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let a = acquire();
        let b = acquire();
        assert_ne!(a.dir, b.dir);
        fs::write(a.dir.join("disk"), b"private").unwrap();
        assert!(Slot::acquire(&root, 2).is_err());
        let reuse = a.dir.clone();
        drop(a);
        // Parallel subprocess tests can inherit the descriptor until exec.
        let c = acquire();
        assert_eq!(c.dir, reuse);
        assert!(!c.dir.join("disk").exists());
        assert!(b.dir.is_dir());
        drop(b);
        drop(c);
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }
}
