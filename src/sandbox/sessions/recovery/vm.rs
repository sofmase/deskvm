//! The interrupted image is absent during boot and hot-plugged only after attestation.
use super::*;
use crate::sandbox;
use block2::RcBlock;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, sel};
use objc2_foundation::{NSArray, NSError, NSObjectProtocol};
use objc2_virtualization::*;

fn prepare(dir: &Path, nonce: &str) -> Result<String> {
    let image = crate::debian::fetch_command_image(|m| eprintln!("{m}"))?;
    crate::template_disk::create_pinned(
        &image,
        &vms_root().join(".cache/template-disks-v1"),
        &dir.join("disk"),
        6 << 30,
        crate::debian::command_image_sha256(),
    )?;
    crate::create_platform_identity(dir)?;
    let mac = crate::random_mac();
    let policy = sandbox::WorkspacePolicy {
        read_only: true,
        ..Default::default()
    };
    // Always use the clean pinned command image and ordinary seed. A prepared
    // cache or the interrupted browser/agent environment is never a boot source.
    sandbox::seed(dir, &mac, None, &policy, false)?;
    let mut data = fs::read_to_string(dir.join("seed/user-data")).map_err(|e| e.to_string())?;
    let mut files = String::new();
    for (file, content) in [
        ("/etc/deskvm-recovery-nonce", nonce),
        (
            "/usr/local/lib/deskvm/recover_project.py",
            include_str!("../../../../guest/sandbox/recover_project.py"),
        ),
        (
            "/usr/local/lib/deskvm/export_project.py",
            include_str!("../../../../guest/sandbox/export_project.py"),
        ),
        (
            "/etc/udev/rules.d/00-deskvm-recovery.rules",
            "SUBSYSTEM==\"block\", SUBSYSTEMS==\"usb\", ENV{UDISKS_IGNORE}:=\"1\", ENV{SYSTEMD_READY}:=\"0\"\n",
        ),
        (
            "/etc/systemd/system/deskvm-recovery.service",
            "[Unit]\nDescription=Read-only project file recovery\nAfter=cloud-final.service\n[Service]\nType=oneshot\nExecStart=/usr/bin/python3 -I /usr/local/lib/deskvm/recover_project.py\nTimeoutStartSec=85\n",
        ),
    ] {
        files.push_str(&format!(
            "  - path: {file}\n    permissions: '0444'\n    content: |\n{}",
            crate::indent(content)
        ));
    }
    if data.matches("runcmd:\n").count() != 1 {
        return Err("Recovery bootstrap changed.".into());
    }
    data = data.replace("runcmd:\n", &(files + "runcmd:\n"));
    data.push_str("  - [udevadm, control, --reload]\n  - [systemctl, daemon-reload]\n  - [systemctl, start, --no-block, deskvm-recovery.service]\n");
    fs::write(dir.join("seed/user-data"), data).map_err(|e| e.to_string())?;
    fs::remove_file(dir.join("seed.iso")).map_err(|e| e.to_string())?;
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
            .arg(dir.join("seed")),
    )?;
    Ok(mac)
}

fn execute(machine: &Machine, script: &str) -> Result<String> {
    let result = machine.execute(
        format!("/usr/bin/python3\0-I\0-c\0{script}").into_bytes(),
        Duration::from_secs(45),
        true,
    )?;
    if result.canceled || result.code != 0 {
        return Err(format!(
            "Recovery capture failed: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    String::from_utf8(result.stdout).map_err(|e| e.to_string())
}

fn record(machine: &Machine, name: &str) -> Result<Value> {
    let script = format!(
        r#"import json,time
from pathlib import Path
until=time.monotonic()+40
path=Path('/run/deskvm-recovery-{name}.json')
while not path.exists():
 error=Path('/run/deskvm-recovery-result.json')
 if error.exists() and not json.loads(error.read_text()).get('ok'):raise RuntimeError(error.read_text())
 if time.monotonic()>=until:raise TimeoutError('Recovery bootstrap did not finish')
 time.sleep(.05)
print(path.read_text())
"#
    );
    serde_json::from_str(&execute(machine, &script)?).map_err(|e| e.to_string())
}

pub(super) fn capture(dir: &Path, prepared: impl FnOnce() -> Result<()>) -> Result<String> {
    let nonce = unique()?;
    let mac = prepare(dir, &nonce)?;
    prepared()?;
    let policy = sandbox::WorkspacePolicy {
        read_only: true,
        ..Default::default()
    };
    let (conf, peer) = sandbox::configuration(dir, &mac, &policy)?;
    if !conf.respondsToSelector(sel!(setUsbControllers:)) {
        return Err(
            "File recovery requires macOS 15 or later for storage attachment after clean boot."
                .into(),
        );
    }
    unsafe {
        let usb = VZXHCIControllerConfiguration::new();
        conf.setUsbControllers(&NSArray::from_slice(&[
            &*usb as &VZUSBControllerConfiguration
        ]));
        conf.validateWithError()
            .map_err(|e| e.localizedDescription().to_string())?;
    }
    let machine = Machine::start((conf, peer))?;
    let result = (|| {
        let ready = record(&machine, "ready")?;
        if ready["nonce"] != nonce || ready["identity"]["boot_id"].as_str().is_none() {
            return Err("Recovery clean-boot identity was not confirmed.".into());
        }
        let usb = unsafe { machine.vm.usbControllers() }
            .firstObject()
            .ok_or("Missing recovery USB controller.")?;
        if unsafe { usb.usbDevices().count() } != 0 {
            return Err("Unexpected recovery USB devices before attachment.".into());
        }
        unsafe {
            let medium = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_cachingMode_synchronizationMode_error(
                VZDiskImageStorageDeviceAttachment::alloc(),&crate::file_url(&dir.join("source-disk")),false,
                VZDiskImageCachingMode::Cached,VZDiskImageSynchronizationMode::Fsync)
                .map_err(|e|e.localizedDescription().to_string())?;
            let config = VZUSBMassStorageDeviceConfiguration::initWithAttachment(
                VZUSBMassStorageDeviceConfiguration::alloc(),
                &medium,
            );
            let device = VZUSBMassStorageDevice::initWithConfiguration(
                VZUSBMassStorageDevice::alloc(),
                &config,
            );
            let (tx, rx) = std::sync::mpsc::channel();
            let attached = RcBlock::new(move |error: *mut NSError| {
                let _ = tx.send(error.as_ref().map(|e| e.localizedDescription().to_string()));
            });
            usb.attachDevice_completionHandler(ProtocolObject::from_ref(&*device), &attached);
            sandbox::wait_for_vm_transition(&rx, Duration::from_secs(10), "attach recovery disk")?;
        }
        let mounted = record(&machine, "result")?;
        if mounted["ok"] != true
            || mounted["nonce"] != nonce
            || mounted["identity"] != ready["identity"]
        {
            return Err(mounted["error"]
                .as_str()
                .unwrap_or("Recovery mount identity changed.")
                .into());
        }
        let expected = serde_json::to_string(&mounted).map_err(|e| e.to_string())?;
        let script = format!(
            r#"import contextlib,io,json,runpy
from pathlib import Path
expected=json.loads({expected:?})
actual=json.loads(Path('/run/deskvm-recovery-result.json').read_text())
assert actual==expected,'Recovery state changed'
helper=runpy.run_path('/usr/local/lib/deskvm/recover_project.py',run_name='recovery_verifier')
helper['verify'](actual['identity'],actual['device'])
output=io.StringIO()
with contextlib.redirect_stdout(output):runpy.run_path('/usr/local/lib/deskvm/export_project.py',run_name='__main__')
helper['verify'](actual['identity'],actual['device'])
print(output.getvalue(),end='')
"#
        );
        execute(&machine, &script)
    })();
    let stopped = machine.stop();
    match (result, stopped) {
        (Ok(archive), Ok(())) => Ok(archive),
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}
