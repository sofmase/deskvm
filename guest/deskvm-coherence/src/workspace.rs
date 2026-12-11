//! Input ownership for a managed guest. The connection identifies the VM and
//! the Mac broker authenticates the controller. Only a completed compositor
//! barrier makes a new epoch usable.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Controller {
    Agent,
    Human,
    Nobody,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub epoch: u64,
    pub window: u32,
    pub controller: Controller,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Click { x: f64, y: f64 },
    Key { code: u32, pressed: bool },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Fence {
        request: u64,
        lease: Lease,
    },
    Input {
        request: u64,
        lease: Lease,
        event: Input,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Barrier {
    pub generation: u64,
    pub request: u64,
    pub lease: Lease,
    pub fence: bool,
}

#[derive(Default)]
pub struct Workspace {
    high_epoch: u64,
    last_request: u64,
    pending: Option<Barrier>,
    live: Option<Lease>,
}

impl Workspace {
    pub fn disconnect(&mut self) {
        self.pending = None;
        self.live = None;
        self.last_request = 0;
    }

    fn reserve(&mut self, barrier: Barrier) -> bool {
        if barrier.request <= self.last_request {
            return false;
        }
        self.last_request = barrier.request;
        if barrier.fence {
            if barrier.lease.epoch <= self.high_epoch {
                return false;
            }
            self.high_epoch = barrier.lease.epoch;
            self.live = None;
        } else if self.live != Some(barrier.lease)
            || barrier.lease.controller == Controller::Nobody
            || self.pending.is_some()
        {
            return false;
        }
        self.pending = Some(barrier);
        true
    }

    fn finish(&mut self, barrier: Barrier) -> bool {
        if self.pending != Some(barrier) {
            return false;
        }
        self.pending = None;
        if barrier.fence {
            self.live = Some(barrier.lease);
        }
        true
    }
}

impl App {
    fn workspace_reply(&mut self, request: u64, lease: Lease, status: &str) {
        let body = serde_json::json!({"request":request,"lease":lease,"status":status}).to_string();
        self.send(
            proto::Msg::new(proto::T_WORKSPACE_REPLY)
                .str(&body)
                .finish(),
            None,
        );
    }

    pub fn workspace_request(&mut self, request: Request) {
        let Some(generation) = self.host.as_ref().map(|h| h.0) else {
            return;
        };
        let (request, lease, input) = match request {
            Request::Fence { request, lease } => (request, lease, None),
            Request::Input {
                request,
                lease,
                event,
            } => (request, lease, Some(event)),
        };
        let fence = input.is_none();
        let barrier = Barrier {
            generation,
            request,
            lease,
            fence,
        };
        if !self.hello || !self.apps || self.workspace.is_none() {
            return;
        }
        if !self.workspace.as_mut().unwrap().reserve(barrier) {
            self.workspace_reply(request, lease, "stale_or_busy");
            return;
        }
        if fence {
            // Clear deferred activations and release keys on the same Wayland
            // connection that the barrier will synchronize.
            self.release_all();
            self.pointer = None;
        }
        let target = self.wins.get(&lease.window).filter(|w| {
            w.announced
                && w.info.normal
                && !w.info.minimized
                && w.info.x11 == 0
                && matches!(
                    w.info.app_id().to_ascii_lowercase().as_str(),
                    "firefox" | "firefox-esr" | "org.mozilla.firefox"
                )
        });
        let mut delivered = false;
        if let Some(w) = target {
            let c = w.info.client;
            delivered = match input {
                None => true,
                Some(_) if self.active != w.info.uuid => false,
                Some(Input::Click { x, y }) => {
                    let (gx, gy) = (x + f64::from(c[0]), y + f64::from(c[1]));
                    if x >= 0.0
                        && y >= 0.0
                        && x < f64::from(c[2])
                        && y < f64::from(c[3])
                        && self.top_at(gx, gy).is_some_and(|t| t.id == lease.window)
                    {
                        self.wl.send(wl::Cmd::Motion { x: gx, y: gy });
                        self.wl.send(wl::Cmd::Button {
                            button: 0x110,
                            pressed: true,
                        });
                        self.wl.send(wl::Cmd::Button {
                            button: 0x110,
                            pressed: false,
                        });
                        true
                    } else {
                        false
                    }
                }
                Some(Input::Key { code, pressed }) if code > 0 && code <= 0x2ff => {
                    self.input(
                        HostMsg::Key {
                            id: lease.window,
                            code,
                            pressed,
                        },
                        true,
                    );
                    true
                }
                Some(_) => false,
            };
        }
        if !delivered {
            self.workspace.as_mut().unwrap().pending = None;
            self.workspace_reply(request, lease, "window_unavailable");
            return;
        }
        self.wl.send(wl::Cmd::Barrier(barrier));
    }

    pub fn workspace_synced(&mut self, barrier: Barrier) {
        if self.host.as_ref().map(|h| h.0) != Some(barrier.generation) {
            return;
        }
        let Some(state) = self.workspace.as_mut() else {
            return;
        };
        if state.finish(barrier) {
            self.workspace_reply(
                barrier.request,
                barrier.lease,
                if barrier.fence { "fenced" } else { "delivered" },
            );
        } else {
            self.workspace_reply(barrier.request, barrier.lease, "superseded");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transfers_reject_delayed_input_in_both_directions() {
        let mut w = Workspace::default();
        let lease = Lease {
            epoch: 1,
            controller: Controller::Agent,
            window: 9,
        };
        let mut fence = Barrier {
            request: 1,
            generation: 1,
            lease,
            fence: true,
        };
        assert!(w.reserve(fence));
        assert!(w.finish(fence));
        for (epoch, controller) in [(2, Controller::Human), (3, Controller::Agent)] {
            let old = fence.lease;
            let action = Barrier {
                request: fence.request + 1,
                fence: false,
                ..fence
            };
            assert!(w.reserve(action));
            fence = Barrier {
                request: action.request + 1,
                lease: Lease {
                    epoch,
                    controller,
                    ..old
                },
                ..fence
            };
            assert!(w.reserve(fence));
            assert!(!w.finish(action));
            assert!(!w.reserve(Barrier {
                request: fence.request + 1,
                fence: false,
                ..fence
            }));
            assert!(w.finish(fence));
            assert!(!w.reserve(Barrier {
                request: fence.request + 2,
                lease: old,
                fence: false,
                ..fence
            }));
            fence.request += 3;
        }
        w.disconnect();
        assert!(!w.reserve(Barrier {
            request: 1,
            fence: false,
            ..fence
        }));
    }
}
