# Workspace parking and explicit resume

The local development preview can park and resume the **same** offline workspace
through Activity, the retained-session API, MCP and the external Deep Agents
backend. It preserves the original machine identity and memory. Independent VM
forks and reusable templates remain separate work.

The existing personal VM suspend/resume workflow remains separate. Reviewed
project results also remain separate: keeping a result retires the VM and retains
the exact reviewed patch, while parking must retain a recoverable runtime.

## Human and agent journeys

1. **A person frees capacity without losing a preview.** The person parks an idle,
   human-controlled workspace. Activity shows saving, then confirms that the
   worker exited and its capacity was released. A second task can run. Resuming
   the first workspace joins the same capacity queue, then reconnects its browser
   under a fresh human lease. Its pending question remains unanswered.
2. **An external harness pauses its work across turns.** The harness parks an idle
   workspace and retains its session/run and lifecycle request identifiers. The
   VM's absolute expiry remains visible. Resume may wait for capacity; the
   harness waits for Ready and refreshes the lease before submitting work. The
   chat and model credentials stay in the external harness.
3. **A person returns a resumed workspace to its agent.** Resume itself does not
   answer the pending question or authorize a different chat. The person inspects
   the current window and explicitly returns control using the existing matching
   request/decision contract. Old input, grants and adoption offers remain invalid.
4. **Restore fails.** A failed attempt is retired before retry. A valid unconsumed
   checkpoint returns to Parked; retry needs a new explicit request. An invalid
   checkpoint settles as Interrupted, disables resume and retains remaining files
   and charges until End/expiry. A failed save can leave no usable memory state.
   Activity distinguishes saved state, worker retirement and authorized control.

## Primitive contract

- An offline VM is fenced against new work before pause/save. The saved set
  contains memory, disk, EFI variables, machine identifier, seed and (when used)
  the browser runtime medium. CPU/RAM/policy, baseline, MAC, control epoch,
  generation and runtime compatibility are recorded in a strict manifest. The
  manifest also binds session/run, original expiry, owner, pending request and
  question digest to the journal's immutable capture intent.
- Components are regular files. Each receives a size and SHA-256 record. Staging
  is private; checkpoint files are read-only. Publication uses an exclusive rename
  after file and staging-directory sync, followed by parent-directory sync. New
  ancestors are synced before publication. Recovery re-syncs this chain before
  removing the source; deletion is parent-synced before releasing storage charges.
- A publication error does not prove that nothing was published. A failed parent
  sync after rename leaves the complete destination intact for reconciliation.
- Restore clones into a separate private attempt. The exact copied bytes are
  validated before VZ opens writable devices. Failed or corrupted copies are
  removed. Attempt paths cannot be inside the source checkpoint, including through
  a symlink alias. Attempt copies are disposable, not durable recovery records.
- VZ restores into the paused state. Install fresh endpoints before resume and
  require a fresh browser fence plus a current frame before treating it as usable.
- The development probe intentionally permits repeated restoration of the same
  checkpoint to test failures. **The broker consumes a generation at Ready.**
  Restoring an already consumed checkpoint could roll back acknowledged work.

`workspace probe-parking` requires `DESKVM_PARKING_PROBE=1`; the normal tools do
not expose it. Its direct calls bypass the broker lifecycle, so it cannot establish
lease authorization, restart recovery, queue fairness or production retention.

## Implemented worker retirement exclusion

Retained workers now inherit a per-workspace file lock at
`.workspaces/worker-locks/<session>.lock`, outside live disks and future checkpoint
or attempt paths. The broker closes its reference after spawning the worker.
The worker verifies the inherited inode, restores close-on-exec, and keeps this
lock and its capacity reservation until process exit, including error reporting
and asynchronous VZ teardown. Cleanup never unlocks or replaces the lock inode.

End, release, revocation, expiry, failed preparation and finalization use the same
guarded deletion. A surviving worker leaves cleanup pending. Session responses
expose `cleanup_pending`, and Activity says **VM retirement or disk cleanup
pending** separately from ended access. A filesystem failure after access is
revoked does not turn that committed change into a failed End or stop revocation
of other sessions. The durable cleanup intent survives a broker restart.

An empty new lock is not evidence that a worker launched by an older build has
exited. Such cleanup holds the admission lock and both actual capacity slots
through deletion. An unrelated active VM can therefore delay legacy cleanup.
The version marker is written only before a new guarded launch; inspecting or
cleaning a legacy workspace never upgrades that marker. Unknown or damaged
markers fail closed. Stable lock files remain after cleanup; session IDs and live
directories are not reused after End.

The isolated queue fixture checks a stopped surviving worker across a broker
crash and End: its disk, lock inode and reservation remain until exit, an
unauthorized duplicate worker cannot touch its disk, and native Activity reports
pending cleanup. It also checks cleanup errors across restart and multi-session
revocation. With `--legacy-binary`, it runs an actual previous-build worker
through an upgrade and two broker crashes before allowing cleanup.

## Durable lifecycle

```mermaid
stateDiagram-v2
    Ready --> Parking: close admission and advance version
    Parking --> Parked: checkpoint published and worker exited
    Parking --> RecoveryPending: uncertain save or retirement
    Parked --> ResumeQueued: explicit resume request
    ResumeQueued --> Parked: cancel before admission
    ResumeQueued --> Restoring: shared capacity and worker exclusion acquired
    Restoring --> Ready: endpoints ready, fence acknowledged, generation consumed
    Restoring --> RecoveryPending: failed or uncertain attempt
    RecoveryPending --> Parked: old worker/attempt retired and checkpoint validated
    Ready --> Ended: end, expiry or revocation
    Parked --> Ended: end, expiry or revocation
```

Expiry/revocation applies in every phase, including intermediate phases omitted
from the diagram's termination arrows. It overrides recovery and deletes retained
runtime state after safe retirement. No automatic command or restore replay.

The broker records each lifecycle request before dispatch, including its original
control version and actor. Retrying the exact request reports its durable outcome
and current workspace; reusing the ID with different parameters fails. A replay
never queues another restore. A failed resume needs a new request ID.

Park requires an idle offline workspace and save support for its actual devices.
It advances the control version, closes command admission, fences browser input,
revokes unused network approvals and cancels adoption offers. A waiting person's
question remains pending. Saving failure retires the exact fenced worker before
validating any published checkpoint; it cannot strand recovery behind that worker.

Each resume gets a new position in the shared FIFO queue. It reserves capacity and
attempt storage before launching a worker under the stable per-session lock. The
attempt has a fresh unique directory, and preparation is never rerun over restored
disks. Current endpoints and a fresh browser fence must be ready before the same
transaction both consumes the saved generation and opens Ready. Waiting-for-human
resumes with no input controller; Take remains necessary before human input.

Canceling a queued resume returns directly to Parked. Canceling a started restore
first retires its worker and removes its attempt. A broker crash before Ready
follows the same guarded reconciliation. After Ready, a crash becomes Interrupted:
the consumed save cannot be used to undo later acknowledged work.

Storage reservations survive restart and cleanup failure. The default budget is
128 GiB per library, configurable from 1–1024 GiB in **Saved VM storage…** or the
owner API. Reservations count logical source/checkpoint/attempt sizes, including
future CoW growth; capture reserves the 16 GiB save-file ceiling before shrinking
to actual immutable component sizes. Admission also requires the aggregate charge
plus 1 GiB below current filesystem free space. This deliberately conservative
accounting is separate from VM/RAM limits and is not a system-wide disk quota.
Checkpoint files are protected by local file permissions; they retain guest
memory and browser state until cleanup. Model credentials stay in the harness.

Full cleanup holds the worker exclusion while durably deleting both the original
live directory and the runtime subtree. Only then are all charges and cleanup
intent removed. Temporary failure retains the charges for retry. End, expiry and
revocation override recovery in every phase. Parking never extends the deadline.

## API and harness use

The authenticated retained request is:

```json
{"action":"lifecycle","session":"<session>","run":"<run>","version":3,
 "request_id":"save-for-later","operation":"park"}
```

Operations are `park`, `resume` and `cancel_resume`. The reply contains
`workspace` and `transition: {request, action, status}`. Acceptance is asynchronous;
poll `reconnect` and use the current version only after Ready. The owner command
has the same shape without `run`. Owner `parking_storage` takes optional `gib`.

MCP exposes `park_workspace`, `resume_workspace`, `cancel_workspace_resume` and
`workspace_status`, with the configured conversation checked before every call.
Keep the original request's lease for replay; use the new lease for subsequent
work. A human handback still requires `workspace_decision` to match its request.

Deep Agents exposes `backend.parking_tool()` for a yielding tool call, or
`park_workspace(request_id)` directly. The external harness observes Parked,
calls `resume_workspace(request_id, observed_version)`, waits for Ready, and uses
`backend.resume()` to bind a fresh backend. The existing `resume()` method only
refreshes an available agent lease; it does not start a parked VM. A pending human
answer remains a separate decision. No guest-installed coding agent is required.

## Verification boundary

Rapid setup calls exposed a command connection race: the runner flushes its final
result before the service exits, while the socket permits one service at a time.
Excess connections can be refused during that interval. A controlled fixture that
held the runner for 0.5 seconds after completion reproduced the next call closing
before dispatch. This matches the documented
[systemd connection limit](https://www.freedesktop.org/software/systemd/man/latest/systemd.socket.html#MaxConnections=).

The host now retries only a closed/reset stream before the hello/request boundary,
with backoff and a shared deadline. A shared admission guard checks cancellation
and expiry during connection establishment and immediately before the first
request write. Partial writes, protocol errors and missing outcomes after dispatch
never authorize replay. The cancellation-ready flag is deliberately separate from
retry eligibility. The delayed fixture checks a persistent execution counter,
cancellation during retry and a retry deadline with no forbidden side effect.

The primitive fixture exercises real command and browser VMs in separate
processes, preserved boot identity/files/browser memory, fresh frames and epochs,
held-key release, corrupt restore copies, rejected browser fences and missing
components. Filesystem tests cover copy corruption/failure, links and malformed
manifests, existing destinations, exclusive publication and post-rename sync failure.

The lifecycle fixture covers one-slot A → park → B → release → resume A, fresh
FIFO admission, request replay, budget rejection, native controls, pending human
questions and original deadlines. Fault cases cover a surviving stopped worker,
crashes before and after Ready, active cancellation, invalid checkpoints and
partial cleanup across restart. The journal tests exercise expiry/revocation at
Ready, storage rollback and stale failure callbacks. Parent-sync failure is
injected in filesystem tests; a real power loss is not simulated.

Command and Firefox lifecycle checks passed, including memory-only browser
state and held-key release. MCP and Deep Agents explicit parking/resume checks
also passed. Exact build and regression results are recorded in the preview
verification file. Physical input and the unrelated personal-VM failed-resume dialog remain
separate acceptance checks.

Timing records distinguish copy verification, VZ restore/resume with endpoint
setup, command readiness, browser readiness and the entire probe. One successful
sample is feasibility evidence, not a latency percentile or startup guarantee.

Apple's API contracts: [save a paused VM](https://developer.apple.com/documentation/virtualization/vzvirtualmachine/savemachinestateto%28url%3Acompletionhandler%3A%29),
[restore to paused state](https://developer.apple.com/documentation/virtualization/vzvirtualmachine/restoremachinestatefrom%28url%3Acompletionhandler%3A%29),
[validate save/restore support](https://developer.apple.com/documentation/virtualization/vzvirtualmachineconfiguration/validatesaverestoresupport%28%29).
