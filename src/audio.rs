//! Play the Linux guest's PipeWire output through the Mac, using the existing guest SSH link.
mod output;

use crate::{ops, vm_log, Config};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind};
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

const GUEST: &str = include_str!("audio/guest.sh");
const RETRY: Duration = Duration::from_secs(12);

struct Bridge {
    child: Child,
    ready: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
}

enum State {
    Running(Bridge),
    RetryAfter(Instant),
}

static BRIDGES: Mutex<BTreeMap<String, State>> = Mutex::new(BTreeMap::new());

impl Bridge {
    fn start(cfg: &Config) -> std::io::Result<Self> {
        let remote = format!("sh -c '{}'", GUEST.replace('\'', "'\\''"));
        let mut child = Command::new("ssh")
            .args(ops::ssh_args(cfg))
            .arg(remote)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let pcm = child.stdout.take().unwrap();
        let log = child.stderr.take().unwrap();
        let ready = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let guest_ready = ready.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(log).lines().map_while(Result::ok) {
                if line == "DeskVM Mac Speakers ready" {
                    guest_ready.store(true, Ordering::Release);
                }
            }
        });
        let finished = ended.clone();
        let cfg = cfg.clone();
        std::thread::spawn(move || {
            if let Err(err) = output::play(BufReader::new(pcm)) {
                if err.kind() != ErrorKind::UnexpectedEof {
                    vm_log(&cfg, &format!("audio: {err}"));
                }
            }
            finished.store(true, Ordering::Release);
        });
        Ok(Self { child, ready, ended })
    }

    fn stop(mut self) {
        // Closing stdin tells the guest to remove its sink and restore the previous output.
        drop(self.child.stdin.take());
        std::thread::spawn(move || {
            for _ in 0..20 {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        });
    }
}

pub(crate) fn ensure(cfg: &Config) {
    if !cfg.mac_audio {
        stop(&cfg.name);
        return;
    }
    let mut bridges = BRIDGES.lock().unwrap();
    match bridges.get(&cfg.name) {
        Some(State::Running(bridge)) if !bridge.ended.load(Ordering::Acquire) => return,
        Some(State::RetryAfter(next)) if Instant::now() < *next => return,
        Some(State::Running(_)) => {
            if let Some(State::Running(bridge)) = bridges.insert(
                cfg.name.clone(), State::RetryAfter(Instant::now() + RETRY),
            ) {
                bridge.stop();
            }
            return;
        }
        _ => {}
    }
    let state = match Bridge::start(cfg) {
        Ok(bridge) => State::Running(bridge),
        Err(err) => {
            vm_log(cfg, &format!("audio: {err}"));
            State::RetryAfter(Instant::now() + RETRY)
        }
    };
    bridges.insert(cfg.name.clone(), state);
}

pub(crate) fn stop(name: &str) {
    if let Some(State::Running(bridge)) = BRIDGES.lock().unwrap().remove(name) {
        bridge.stop();
    }
}

pub(crate) fn status(cfg: &Config) -> &'static str {
    if !cfg.mac_audio {
        return "VirtIO audio";
    }
    match BRIDGES.lock().unwrap().get(&cfg.name) {
        Some(State::Running(bridge)) if bridge.ready.load(Ordering::Acquire)
            && !bridge.ended.load(Ordering::Acquire) => "Mac Speakers connected",
        _ => "Waiting for the guest sound session",
    }
}
