//! Opt-in host timing for isolated startup benchmarks; no commands or guest data.
use super::*;
use std::os::unix::fs::OpenOptionsExt;

pub(super) struct Trace {
    enabled: bool,
    started: Instant,
    steps: Vec<(&'static str, f64)>,
}

impl Trace {
    pub(super) fn new() -> Self {
        Self {
            enabled: std::env::var("DESKVM_STARTUP_TRACE").as_deref() == Ok("1"),
            started: Instant::now(),
            steps: Vec::new(),
        }
    }

    pub(super) fn mark(&mut self, phase: &'static str) {
        if self.enabled {
            self.steps.push((phase, self.started.elapsed().as_secs_f64()));
        }
    }

    pub(super) fn finish(&self, directory: &Path) {
        if !self.enabled {
            return;
        }
        let result = (|| -> Result<(), String> {
            let output = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(directory.join("startup-timing.json"))
                .map_err(|e| e.to_string())?;
            serde_json::to_writer(output, &self.steps).map_err(|e| e.to_string())
        })();
        if let Err(error) = result {
            eprintln!("Startup timing unavailable: {error}");
        }
    }
}
