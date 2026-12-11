# Workspace parking: checkpoint foundation and remaining lifecycle

The checkpoint primitive is a development-only step toward resuming the **same**
workspace. It preserves the original machine identity and memory. It does not
create an independent VM fork, and it is not yet exposed through Activity, MCP or
the retained-session API.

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
4. **Restore fails.** A failed attempt is retired before retry. The original
   unconsumed checkpoint remains available until the original deadline, unless
   access is revoked or the workspace is ended. Activity distinguishes checkpoint
   availability, worker retirement, capacity release and authorized control.

## Primitive contract

- An offline VM is fenced against new work before pause/save. The saved set
  contains memory, disk, EFI variables, machine identifier, seed and (when used)
  the browser runtime medium. CPU/RAM/policy, baseline, MAC, control epoch,
  generation and runtime compatibility are recorded in a strict manifest.
- Components are regular files. Each receives a size and SHA-256 record. Staging
  is private; checkpoint files are read-only. Publication uses an exclusive rename
  after file and staging-directory sync, followed by parent-directory sync.
- A publication error does not prove that nothing was published. A failed parent
  sync after rename leaves the complete destination intact for reconciliation.
- Restore clones into a separate private attempt. The exact copied bytes are
  validated before VZ opens writable devices. Failed or corrupted copies are
  removed. Attempt paths cannot be inside the source checkpoint, including through
  a symlink alias. Attempt copies are disposable, not durable recovery records.
- VZ restores into the paused state. Install fresh endpoints before resume and
  require a fresh browser fence plus a current frame before treating it as usable.
- The development probe intentionally permits repeated restoration of the same
  checkpoint to test failures. **Production must consume a generation at Ready.**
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

## Required lifecycle integration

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

Implementation gates, in dependency order:

1. Bind a checkpoint generation and manifest digest to its durable session/run,
   current policy, original expiry, resume owner and pending human request. Reject
   unsupported profiles before closing live admission. Validate save support for
   the actual device configuration before beginning the transition.
2. Reuse the implemented stable worker exclusion for every future restore attempt.
   Never replace its inode while a worker might still survive. A complete saved
   set does not establish worker exit or free a reservation. The existing guarded
   cleanup covers live workspaces; checkpoint and attempt cleanup must join it.
3. Add transactional lifecycle request/replay records. Parking invalidates old
   leases, grants and adoption offers. It rejects active commands and in-use grants.
   A failed park may return to Ready only after a confirmed resume and new fence;
   uncertainty keeps admission closed until retirement or explicit recovery.
4. Give each resume admission a new FIFO position. Preserve session/run and the
   absolute deadline. Queue cancellation returns to Parked; canceling an active
   restore first retires the attempt. Reconnection does not silently restart it.
5. Atomically consume the generation when the restored workspace becomes Ready.
   Failures before that commitment preserve the original; after commitment, no
   later crash/retry may revive it. Endpoints/fences must be ready before commit,
   but no tool or viewer can exercise the new control lease before commit.
6. Reserve storage across staging, retained checkpoints, attempts and failed
   cleanup. Coordinate concurrent reservations and recheck free space. CoW saves
   initial copying but later guest writes still allocate blocks. Keep original
   checkpoints until the lifecycle transaction makes their cleanup safe.
7. Extend the owner UI, retained API and harness adapters with asynchronous
   progress, cancellation, original deadline, fresh control version and explicit
   recovery status. Resume a human-owned workspace as human-owned, without an
   implicit answer or adoption. Keep personal named VM behavior unchanged.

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

Before exposing Park/Resume, also test crash boundaries at publication, retirement
and Ready commitment; one-slot A → park → B → release → resume A; simultaneous
resume/cancel/revoke; pending human requests; original expiry; storage reservation
failure; repeated request IDs; and absence of duplicate surviving workers.

Timing records distinguish copy verification, VZ restore/resume with endpoint
setup, command readiness, browser readiness and the entire probe. One successful
sample is feasibility evidence, not a latency percentile or startup guarantee.

Apple's API contracts: [save a paused VM](https://developer.apple.com/documentation/virtualization/vzvirtualmachine/savemachinestateto%28url%3Acompletionhandler%3A%29),
[restore to paused state](https://developer.apple.com/documentation/virtualization/vzvirtualmachine/restoremachinestatefrom%28url%3Acompletionhandler%3A%29),
[validate save/restore support](https://developer.apple.com/documentation/virtualization/vzvirtualmachineconfiguration/validatesaverestoresupport%28%29).
