//! Bounded viewer input admission with an ordered, reserved key-release path.
use crate::sandbox::sessions::window::Input;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reset {
    pub version: i64,
    pub window: u32,
    pub generation: u64,
}

pub(crate) enum Outcome {
    Failed {
        version: i64,
        window: u32,
        error: String,
    },
    Released {
        reset: Reset,
        result: Result<(), String>,
    },
}

enum Work {
    Input {
        version: i64,
        window: u32,
        event: Input,
    },
    Release(Reset),
}

pub(crate) struct Queue {
    sender: mpsc::Sender<Work>,
    pending: Arc<AtomicUsize>,
}

impl Queue {
    pub(crate) fn new(
        mut deliver: impl FnMut(i64, u32, &Input) -> Result<(), String> + Send + 'static,
        report: impl Fn(Outcome) + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let count = pending.clone();
        std::thread::spawn(move || {
            let mut held = BTreeMap::<(i64, u32), BTreeSet<u32>>::new();
            for work in receiver {
                match work {
                    Work::Input {
                        version,
                        window,
                        event,
                    } => {
                        let keys = held.entry((version, window)).or_default();
                        if let Input::Key {
                            code,
                            pressed: true,
                        } = event
                        {
                            // A missing acknowledgment can still mean the key reached the guest.
                            keys.insert(code);
                        }
                        let result = deliver(version, window, &event);
                        if result.is_ok() {
                            if let Input::Key {
                                code,
                                pressed: false,
                            } = event
                            {
                                keys.remove(&code);
                            }
                        }
                        count.fetch_sub(1, Ordering::SeqCst);
                        if let Err(error) = result {
                            report(Outcome::Failed {
                                version,
                                window,
                                error,
                            });
                        }
                    }
                    Work::Release(reset) => {
                        let keys = held.entry((reset.version, reset.window)).or_default();
                        let mut result = Ok(());
                        for code in keys.clone() {
                            match deliver(
                                reset.version,
                                reset.window,
                                &Input::Key {
                                    code,
                                    pressed: false,
                                },
                            ) {
                                Ok(()) => {
                                    keys.remove(&code);
                                }
                                Err(error) => {
                                    result = Err(error);
                                }
                            }
                        }
                        report(Outcome::Released { reset, result });
                    }
                }
            }
        });
        Self { sender, pending }
    }

    pub(crate) fn send(&self, version: i64, window: u32, event: Input) -> Result<(), String> {
        if self.pending.fetch_add(1, Ordering::SeqCst) >= 64 {
            self.pending.fetch_sub(1, Ordering::SeqCst);
            return Err("Input queue is full.".into());
        }
        if self
            .sender
            .send(Work::Input {
                version,
                window,
                event,
            })
            .is_err()
        {
            self.pending.fetch_sub(1, Ordering::SeqCst);
            return Err("Input connection closed.".into());
        }
        Ok(())
    }

    pub(crate) fn release(&self, reset: Reset) -> Result<(), String> {
        // The view admits one recovery marker and pauses ordinary input until its reply.
        self.sender
            .send(Work::Release(reset))
            .map_err(|_| "Input connection closed.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    #[test]
    fn saturated_queue_reserves_release_and_preserves_reset_scope() {
        let (started_tx, started_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let (report_tx, report_rx) = mpsc::channel();
        let log = Arc::new(Mutex::new(Vec::new()));
        let delivered = log.clone();
        let mut first = true;
        let queue = Queue::new(
            move |version, window, event| {
                if first {
                    first = false;
                    started_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                }
                if let Input::Key { code, pressed } = event {
                    delivered
                        .lock()
                        .unwrap()
                        .push((version, window, *code, *pressed));
                }
                Ok(())
            },
            move |outcome| {
                report_tx.send(outcome).unwrap();
            },
        );
        queue
            .send(
                2,
                7,
                Input::Key {
                    code: 42,
                    pressed: true,
                },
            )
            .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        for _ in 1..64 {
            queue
                .send(
                    2,
                    7,
                    Input::Key {
                        code: 35,
                        pressed: true,
                    },
                )
                .unwrap();
        }
        assert!(
            queue
                .send(
                    2,
                    7,
                    Input::Key {
                        code: 42,
                        pressed: false
                    }
                )
                .is_err()
        );
        let reset = Reset {
            version: 2,
            window: 7,
            generation: 1,
        };
        queue.release(reset).unwrap();
        resume_tx.send(()).unwrap();
        let Outcome::Released {
            reset: reply,
            result,
        } = report_rx.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("unexpected input failure")
        };
        assert_eq!(reply, reset);
        result.unwrap();
        assert_eq!(
            &log.lock().unwrap()[64..],
            &[(2, 7, 35, false), (2, 7, 42, false)]
        );
        queue
            .send(
                4,
                9,
                Input::Key {
                    code: 29,
                    pressed: true,
                },
            )
            .unwrap();
        // An old cleanup keeps its original scope even after a new lease sends input.
        queue.release(reset).unwrap();
        let Outcome::Released {
            reset: reply,
            result,
        } = report_rx.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("unexpected input failure")
        };
        assert_eq!(reply, reset);
        result.unwrap();
        assert_eq!(log.lock().unwrap().last(), Some(&(4, 9, 29, true)));
    }
}
