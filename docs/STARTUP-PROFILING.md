# Workspace startup profiling

The opt-in profiler measures the existing retained-workspace path. It does not change
the boot path, create a warm pool, or provide independent memory forks. Personal VMs
and disposable `sandbox run` calls do not produce these worker traces.

## What is measured

`DESKVM_STARTUP_TRACE=1` records static phase names and cumulative monotonic durations
in the retained worker's private `startup-timing.json` (`0600`). It records no command,
project contents, credentials or guest output. A trace write failure does not fail a VM.
The file is written only after the guest command readiness probe succeeds; a missing
file is not evidence that startup succeeded. Tracing is off by default.

| Worker phase | Meaning |
|---|---|
| `image_available` | The selected source image is available. |
| `disk_cloned` | Pinned raw-template preparation and this VM's independent disk clone finished. |
| `identity_created` | Fresh VZ machine identity and MAC preparation finished. |
| `seed_created` | This launch's cloud-init seed and any browser runtime volume are prepared. |
| `vm_started` | VZ's fresh-start callback completed; the guest is not necessarily ready. |
| `vm_restored_paused` | A saved same-VM attempt was restored paused; this is not a fresh launch. |
| `endpoints_installed` | Required host endpoints are installed and, for a restore, the VM resumed. |
| `guest_command_ready` | The restricted guest command service passed its private readiness probe. |

The profiler separately times the external request through:

- A successful command reading a known file from the approved 256 KiB project.
- Broker Ready, a painted Firefox button and a confirmed click changing that page.

Worker timing starts inside the worker process, later than the external request. Do
not subtract values from those two clocks and attribute the difference exclusively
to browser initialization. Managed frame arrival, the acknowledged control fence and
durable Ready should receive separate broker instrumentation in a browser-specific
optimization experiment.

## Reproduce

Build and sign with `./build.sh`, then use the existing pinned test inputs:

```sh
python3 tools/profile-workspace-startup.py \
  --binary target/release/deskvm \
  --template /absolute/path/to/debian-base.qcow2 \
  --desktop-template /absolute/path/to/debian-desktop.qcow2 \
  --browser-pack /absolute/path/to/workspace-browser-v2.tar \
  --output /absolute/path/to/new-profile.json
```

The default is five launches per kind in two fresh, isolated libraries. The first
successful launch prepares the raw disk cache; later attempts are labeled
**subsequent**, because an earlier failure does not establish a cache hit. No VM is
prewarmed. Input hashes and the host configuration are recorded. Image download,
browser runtime installation and model inference are outside the measured request.

This is a small diagnostic sample, not a new p95 claim. The existing
`benchmark-workspaces.py` and `benchmark-browser-workspaces.py` measure repeated
single and paired useful-work endpoints with larger samples.

The report remains `running` until completion, and records launch, setup and cleanup
failures. Overall success requires every requested trial and confirmed retirement.
Shutdown attempts End for every live session. If normal quit fails, only the fixture's
own broker process is killed and reaped. Its directory is removed only after broker
exit and acquisition of every worker, capacity and owner exclusion. An uncertain
retirement preserves the directory and reports its path. Never delete that directory
while a worker might still own its disks.

`python3 tools/check-startup-profile-cleanup.py` exercises failed quit, a surviving
worker after broker exit, continuing End after an individual failure, and setup
failure reporting without launching a VM.

## Findings and next experiment

The initial five-launch diagnostic run found approximately 3.3 seconds to useful
command output and 6.6 seconds to a confirmed Firefox click on subsequent launches.
Cached disk cloning took milliseconds. Most elapsed time followed VZ's start callback.
These observations support investigating guest initialization before optimizing disk
cloning further. The raw samples and exact executable identity accompany the local
startup study.

A separate no-project guest inspection showed cloud-init stages ending around
2.15 seconds of guest uptime. That fixture differs from the measured project and
browser guests; it does not establish a causal time budget for either one.

The following plan guided the subsequent opt-in **prepared OS disk experiment for
command workspaces**, now implemented and described in
[Prepared command OS](PREPARED-COMMAND-OS.md):

1. Build once from the pinned pristine distribution image. Install only the static
   runner, service units and locked accounts. No project, credential, user command
   or browser profile may enter that cache.
2. Keep baseline import, effective policy and readiness specific to each launch.
   Cache identity includes distribution hash, guest-runtime files and bootstrap
   schema. Publish immutable validated content atomically; enforce a storage bound.
   Any builder VM consumes ordinary agent capacity.
3. Each launch retains independent disks, fresh VZ identity, EFI state and MAC, plus
   fresh guest identity and entropy. Reusable cloud-init instance state, random seeds
   and application profiles are excluded. Verify those properties, rather than
   assuming that fresh host identity regenerates every guest identity.
4. Keep the current EFI boot path and same-VM Park/Resume contract for this first
   experiment. Compare existing and prepared paths using alternating sets of at
   least 20 launches with the identical 256 KiB baseline. Report first-build cost,
   all attempts/failures and request-to-verified-output latency. Check independent
   writes, read-only enforcement, corrupted-cache handling and resume.
5. Expand to Firefox only if command-path gains justify the cache complexity.
   If startup remains above the target, evaluate one clean VM prewarmed and assigned
   once as a separate lifecycle change.

A warm VM would count against the RAM/VM budget while idle and yield to earlier
queued work. Assignment must atomically bind the currently authorized client,
baseline, effective policy, chat and run, then establish a fresh control fence.
Revocation and deadlines must be rechecked. Never recycle a VM after assignment or
uncertain assignment, and preserve explicit adoption for human-origin copies.
Report warm preparation cost, idle resources, hit rate and miss latency separately.

Neither prepared disks nor one-use prewarming establishes independent memory forks.
The targets remain a one-second warm command, two-second interactive Firefox and
three-second pair of ready forks; the measured current path exceeds them.

Apple's [Containerization project](https://github.com/apple/containerization) describes
an optimized kernel and lightweight init for its sub-second startup path. That is a
different guest design, not evidence that changing DeskVM's host wrapper alone will
reach those timings. Any future direct-kernel experiment must check its exact
configuration with Apple's
[save/restore validation API](https://developer.apple.com/documentation/virtualization/vzvirtualmachineconfiguration/validatesaverestoresupport%28%29?language=objc)
and preserve the promised lifecycle capabilities.
