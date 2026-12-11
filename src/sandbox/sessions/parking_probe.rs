//! Development probe; lifecycle controls remain unavailable until recovery is implemented.
use super::*;
use crate::sandbox::checkpoint;

// Controlled service-teardown delay in this disposable test VM only. The guest
// reports completion before exiting, keeping its MaxConnections=1 slot occupied.
fn delay_teardown(dir: &Path) -> Result<()> {
    if std::env::var("DESKVM_PARKING_PROBE_DELAY_EXIT").as_deref() != Ok("1") {
        return Ok(());
    }
    let runner = include_str!("../../../guest/sandbox/runner.py");
    let marker =
        "    send(b\"C\" if canceled else b\"X\", bytes([code if code >= 0 else 128 - code]))";
    let delayed = runner.replace(marker, &format!("{marker}\n    time.sleep(0.5)"));
    if delayed == runner {
        return Err("Missing teardown fixture marker.".into());
    }
    let seed = dir.join("seed");
    let data = fs::read_to_string(seed.join("user-data")).map_err(|e| e.to_string())?;
    let patched = data.replacen(&crate::indent(runner), &crate::indent(&delayed), 1);
    if patched == data {
        return Err("Missing runner in probe seed.".into());
    }
    fs::write(seed.join("user-data"), patched).map_err(|e| e.to_string())?;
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
            .arg(seed),
    )?;
    Ok(())
}

fn with_run_loop<T: Send + 'static>(
    call: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(call());
    });
    super::super::wait(&rx, Instant::now() + Duration::from_secs(100))?
}

fn window(machine: &Machine) -> Result<(Arc<window::Link>, window::transport::Endpoint)> {
    let (host, guest) = UnixStream::pair().map_err(|e| e.to_string())?;
    let link = window::Link::new(host)?;
    let endpoint = window::transport::Endpoint::install(machine, guest)?;
    Ok((link, endpoint))
}

fn started(link: &Arc<window::Link>, epoch: i64) -> Result<()> {
    let link = link.clone();
    with_run_loop(move || link.start(epoch, "human"))
}

fn click(link: &Arc<window::Link>, epoch: i64) -> Result<()> {
    input(
        link,
        epoch,
        window::Input::Click { x: 200.0, y: 200.0 },
        "delivered",
    )
}

fn input(
    link: &Arc<window::Link>,
    epoch: i64,
    event: window::Input,
    expected: &'static str,
) -> Result<()> {
    let id = link.observe(None, false)?["window"]
        .as_u64()
        .ok_or("No browser window.")? as u32;
    let link = link.clone();
    with_run_loop(move || {
        let reply = link.input(epoch, "human", id, &event)?;
        if reply["status"] != expected {
            return Err(format!(
                "Expected input status {expected}, observed {reply}."
            ));
        }
        Ok(())
    })
}

fn title(link: &Arc<window::Link>, expected: &str) -> Result<String> {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let view = link.observe(None, false)?;
        let title = view["title"].as_str().unwrap_or("");
        if title.contains(expected) {
            return Ok(title.into());
        }
        if Instant::now() >= until {
            return Err(format!("Expected title {expected}, observed {title}."));
        }
        super::super::pump(until)?;
    }
}

fn state(machine: &Machine, expected_executions: u64) -> Result<(Value, u32)> {
    let script = "import json,os\nassert not os.path.exists('dispatch-should-not-happen')\nwith open('probe-executions','a') as f: f.write('x')\nprint(json.dumps({'boot_id':open('/proc/sys/kernel/random/boot_id').read().strip(),'file':open('persist').read(),'executions':len(open('probe-executions').read())}))";
    let result = machine.execute(
        format!("python3\0-I\0-c\0{script}").into_bytes(),
        Duration::from_secs(15),
        true,
    )?;
    if result.code != 0 {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    let mut value: Value = serde_json::from_slice(&result.stdout).map_err(|e| e.to_string())?;
    if value["executions"] != expected_executions {
        return Err(format!(
            "A probe command did not execute exactly once: {value}"
        ));
    }
    value
        .as_object_mut()
        .ok_or("Invalid probe state.")?
        .remove("executions");
    Ok((value, result.connection_retries))
}

pub(super) fn run(mode: &str, directory: &Path, baseline: &str, kind: &str) -> Result<()> {
    if std::env::var("DESKVM_PARKING_PROBE").as_deref() != Ok("1") {
        return Err(
            "This development probe is not an available workspace lifecycle command.".into(),
        );
    }
    if !matches!(kind, "commands" | "browser")
        || !matches!(
            mode,
            "save" | "restore" | "restore-broken" | "restore-stale-fence"
        )
        || (mode == "restore-stale-fence" && kind != "browser")
    {
        return Err("Invalid parking probe mode.".into());
    }
    let mut policy = super::super::WorkspacePolicy::default();
    policy.browser = kind == "browser";
    let slot = Slot::reserve(&vms_root().join(".sandboxes"), policy.memory_gib, true)?
        .ok_or("No test VM capacity.")?;
    if mode == "save" {
        let mac = super::super::prepare(&slot.dir, Some(baseline), &policy, false)?;
        delay_teardown(&slot.dir)?;
        let machine = Machine::boot(&slot.dir, &mac, &policy)?;
        let bridge = if policy.browser {
            Some(window(&machine)?)
        } else {
            None
        };
        let result = machine
            .execute(
                b"sh\0-c\0printf saved-file > persist; : > probe-executions".to_vec(),
                Duration::from_secs(15),
                true,
            )
            .map_err(|e| format!("Checkpoint setup write: {e}"))?;
        if result.code != 0 {
            return Err("Could not write test file.".into());
        }
        let guards_verified =
            std::env::var("DESKVM_PARKING_PROBE_DELAY_EXIT").as_deref() == Ok("1");
        if guards_verified {
            let flag = Arc::new(super::super::AtomicBool::new(false));
            let cancel = flag.clone();
            let setter = thread::spawn(move || {
                thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Release);
            });
            let canceled = machine.execute_cancelable(
                b"touch\0dispatch-should-not-happen".to_vec(),
                Duration::from_secs(5),
                super::super::CommandOutput::Capture,
                Some(&flag),
            )?;
            setter
                .join()
                .map_err(|_| "Cancellation fixture panicked.")?;
            if !canceled.canceled || canceled.connection_retries == 0 {
                return Err("Cancellation did not stop a pre-dispatch retry.".into());
            }
            let expired = machine.execute(
                b"touch\0dispatch-should-not-happen".to_vec(),
                Duration::from_millis(60),
                true,
            );
            if !expired.is_err_and(|e| e.contains("deadline exceeded")) {
                return Err("Retry dispatch exceeded its original deadline.".into());
            }
        }
        let (before, retries) =
            state(&machine, 1).map_err(|e| format!("Checkpoint setup read: {e}"))?;
        let mut setup_handshake_retries = result.connection_retries + retries;
        for sequence in 1..=8 {
            let (repeated, retries) = state(&machine, sequence + 1)
                .map_err(|e| format!("Checkpoint repeated read {sequence}: {e}"))?;
            setup_handshake_retries += retries;
            if repeated != before {
                return Err("Checkpoint setup state changed unexpectedly.".into());
            }
        }
        let mut before_title = None;
        if let Some((link, _)) = &bridge {
            started(link, 1)?;
            eprintln!("Browser initial view: {}", link.observe(None, false)?);
            title(link, "Parking 0")?;
            click(link, 1)?;
            before_title = Some(title(link, "Parking 1")?);
            input(
                link,
                1,
                window::Input::Key {
                    code: 42,
                    pressed: true,
                },
                "delivered",
            )?;
            let sender = link.clone();
            with_run_loop(move || sender.fence(2, "nobody"))?;
            input(
                link,
                1,
                window::Input::Key {
                    code: 42,
                    pressed: false,
                },
                "stale_or_busy",
            )?;
        }
        eprintln!("Agent VM ready; capturing matched state.");
        let start = Instant::now();
        checkpoint::capture(
            &machine,
            &slot.dir,
            directory,
            &mac,
            &policy,
            "offline",
            Some(baseline),
            2,
            &unique()?,
        )?;
        let seconds = start.elapsed().as_secs_f64();
        machine.stop()?;
        checkpoint::validate(directory)?;
        println!(
            "{}",
            json!({"saved":true,"before":before,"browser_title":before_title,"capture_seconds":seconds,"setup_handshake_retries":setup_handshake_retries,"guards_verified":guards_verified})
        );
    } else {
        let start = Instant::now();
        let attempt = slot.dir.join("attempt");
        let manifest = checkpoint::attempt(directory, &attempt)?;
        let verify_seconds = start.elapsed().as_secs_f64();
        if mode == "restore-broken" {
            use std::io::Seek;
            let mut file = OpenOptions::new()
                .write(true)
                .open(attempt.join("memory.vzvmsave"))
                .map_err(|e| e.to_string())?;
            file.rewind()
                .and_then(|_| file.write_all(&[0; 128]))
                .and_then(|_| file.sync_all())
                .map_err(|e| e.to_string())?;
        }
        eprintln!("Restoring a separate attempt; original checkpoint is read-only.");
        let restore = Instant::now();
        let machine = Machine::restore_paused(&attempt, &manifest)?;
        let bridge = if manifest.policy.browser {
            Some(window(&machine)?)
        } else {
            None
        };
        machine.resume()?;
        let restore_seconds = restore.elapsed().as_secs_f64();
        let (after, restore_handshake_retries) = state(&machine, 10)?;
        let command_ready_seconds = start.elapsed().as_secs_f64();
        let mut restored_title = None;
        let mut continued_title = None;
        let mut released_modifier_title = None;
        let mut browser_ready_seconds = None;
        if let Some((link, _)) = &bridge {
            if mode == "restore-stale-fence" {
                let rejected = started(link, manifest.epoch);
                machine.stop()?;
                return match rejected {
                    Err(error) => Err(format!(
                        "Restored browser rejected the stale controller: {error}"
                    )),
                    Ok(()) => {
                        Err("Probe failure: restored browser accepted the stale controller.".into())
                    }
                };
            }
            started(link, manifest.epoch + 1)?;
            restored_title = Some(title(link, "Parking 1")?);
            browser_ready_seconds = Some(start.elapsed().as_secs_f64());
            input(
                link,
                1,
                window::Input::Click { x: 200.0, y: 200.0 },
                "stale_or_busy",
            )?;
            click(link, manifest.epoch + 1)?;
            continued_title = Some(title(link, "Parking 2")?);
            input(
                link,
                manifest.epoch + 1,
                window::Input::Key {
                    code: 35,
                    pressed: true,
                },
                "delivered",
            )?;
            input(
                link,
                manifest.epoch + 1,
                window::Input::Key {
                    code: 35,
                    pressed: false,
                },
                "delivered",
            )?;
            released_modifier_title = Some(title(link, "Parking 2 key:h")?);
        }
        let probe_seconds = start.elapsed().as_secs_f64();
        machine.stop()?;
        println!(
            "{}",
            json!({"restored":true,"after":after,"browser_title":restored_title,"continued_title":continued_title,"released_modifier_title":released_modifier_title,"verification_seconds":verify_seconds,"restore_seconds":restore_seconds,"command_ready_seconds":command_ready_seconds,"browser_ready_seconds":browser_ready_seconds,"probe_seconds":probe_seconds,"restore_handshake_retries":restore_handshake_retries})
        );
    }
    Ok(())
}
