# Prepared command OS experiment

`DESKVM_PREPARED_OS=1` opts an isolated library into a prepared OS disk for **offline,
command-only** workspaces and disposable commands. The ordinary path remains the
default. The environment switch leaves graphical and approved-HTTPS workspaces on their existing paths.

[Light workspaces](GUIDE.md#light-workspaces) use explicit offline policies or `sandbox run --light` without this environment switch. The command variant shares this command cache. The browser variant uses a separate `.cache/prepared-browser-v1` recipe, including the preview scripts and activation units. The builder receives no project, runtime pack or browser session. A fresh VM attaches the verified pack read-only before boot. The worker requests activation over vsock port 7112 after an authorized observation. The runner cannot open vsock connections. The Library waits for the full frame and an acknowledged control fence before delivering input.

Each clone boots a new kernel. A fork starts from the approved files and does not copy running processes or browser state.

## Firefox on first view

A development build on one Apple M5 Mac with 24 GiB ran the same small project page, Firefox pack, two virtual CPUs and 2 GiB per VM. All 20 cached singles and 20 cached pairs per path completed. The click measurement starts at acquisition and ends when the visible page changes. Both members of a pair must respond. Other work ran on the Mac during these trials.

| Cached request | Ordinary median | Light median | Ordinary p95 | Light p95 |
| --- | ---: | ---: | ---: | ---: |
| Single VM ready | 6.30 s | 2.51 s | 7.12 s | 3.97 s |
| Single confirmed click | 6.84 s | 4.80 s | 7.87 s | 7.31 s |
| Both clicks confirmed | 7.49 s | 5.57 s | 10.28 s | 8.01 s |

The ordinary path waits for a window before declaring readiness. Light exposes the command service first. The first click without an existing raw disk cache took 14.06 s on the ordinary path and 18.40 s on Light, including its one-time sealing step. Download and pack installation were outside the timer. These are development measurements on a synthetic page. They do not estimate total Mac memory consumption or predict performance on a large app.

Run `tools/benchmark-browser-workspaces.py` once with defaults and once with `--light` using the same local template, desktop template and browser pack. Choose a different output file each time. Use `--light --memory-gib 1` for the smaller configuration. `tools/test_light_workspaces.py` covers real 1 GiB forks, command concurrency, parking and return of control.

## Earlier command trials

Retained workers inherit this setting from their library process. For disposable MCP
calls, set `DESKVM_PREPARED_OS=1` explicitly in the MCP server's environment as well;
an SDK may filter environment variables instead of inheriting every host setting.

The final-build comparison used 20 alternating subsequent single launches and 20
pairs per path on an Apple M5 with 24 GiB RAM and macOS 26.6.2. Each guest had 2 vCPUs,
2 GiB RAM and the identical approved 256 KiB project. All trials passed.

| Request through verified command output | Ordinary OS | Prepared OS |
|---|---:|---:|
| First launch, including cache preparation | 5.34 s | 13.29 s |
| Subsequent single, median / p95 | 3.31 / 3.37 s | 1.99 / 2.04 s |
| Both independent copies, median / p95 | 3.42 / 3.48 s | 2.02 / 2.12 s |

The median improvement over ordinary startup is approximately 40%. The earlier
prepared preview measured 2.83 s for one cached command; the current image removes a
confirmed mount-monitor delay and suppresses generated SSH listeners. See
[the boot correction and upgrade boundaries](PREPARED-BOOT.md). Pair trials keep both VMs alive until
both commands finish and verify distinct VZ identities. They acquire independent
copies of the same baseline; they do not restore or branch a live memory image.
Image download and model inference were excluded. This does not reach the one-second
single-command target or accelerate Firefox. The accompanying local evidence records
the exact benchmark executable.

## What is prepared

Inside the requesting worker's existing VM/RAM reservation, a pristine pinned Debian
base boots once with only embedded DeskVM runtime files and locked accounts. It receives
no project, client credential, user command or browser profile. The builder and requested
workspace run sequentially, so construction does not silently consume another VM slot.

After cloud-init finishes, the sealer stops and temporarily masks identity/random-seed
writers, disables cloud-init and unnecessary networking/SSH, clears both Linux and D-Bus
machine-ID sources, removes seed state, keys, builder networking and cloud-init state,
and arranges the command socket's dependency on per-launch initialization. It emits a
receipt bound to the runtime recipe and a fresh build nonce, then requests poweroff.

The host requires natural Stopped state and the matching receipt. Cancellation,
timeout or a host-forced stop cannot turn a failed build into success. Writable VZ
attachments close before hashing and publication. Disk and verification metadata are
published together, with file/directory synchronization and exclusive rename.

The recipe includes the pinned image hash and the embedded builder, bootstrap and
runtime sources. `.cache/prepared-command-v1` retains one prepared recipe; obsolete
recipes and interrupted staging are removed only under its stable exclusion. The
prepared image is 8 GiB logically, matching the pinned source. Construction requires
10 GiB of free headroom; existing raw-template storage and active workspace clones
are separate. APFS copy-on-write can make physical consumption smaller. Unknown cache
directories are preserved instead of being deleted automatically.

The cached disk is read-only. Validation binds its size, checksum and file identity;
changed metadata requires a checksum check. The host clones the opened file and checks
that it did not change during cloning. Changed bytes fail closed. The cache is local
owner-controlled derived data, not a signed artifact for import from another party.

## What remains specific to each launch

Every clone gets its own disk, VZ identity, EFI variables and MAC. The generic disk has
an empty Linux machine ID, no saved random seed or SSH host keys, and no project or
workspace policy. The kernel starts fresh with the VZ entropy device; initialization
also waits for the kernel random generator.

An early, fixed guest service reads a bounded seed containing only a schema number,
recipe, read-only flag and optional approved-baseline hash. It rejects duplicate or
unknown fields and incorrect types. The archive is imported as `deskvm-runner`, using
the existing bounded extractor and digest verification. Only after policy and import
succeed does it create a root-owned marker for this boot. Both the command socket and
supervisor depend on that initialization; no-project calls use the same gate.

The existing restricted command supervisor and host authority checks remain in force.
The source cache receives none of the workspace's later writes. A stopped-disk inspection
uses a read-only mount without journal replay to check the actual sealed filesystem.

## Recovery and limits

Normal prepared workspaces use the same devices and checkpoint components as existing
command workspaces. Park saves this workspace's own disk, seed, identity and memory;
Resume does not consult or rerun the global prepared-image builder. Removing the global
cache must not affect an already-created or parked VM.

An interrupted builder holds its cache exclusion until its worker process exits. A
concurrent waiter may rebuild only after that retirement. Cache waits are bounded and
cancellation-aware; normal workspace expiry, revocation, queueing and admission checks
still apply. An error preserves incomplete builder evidence until a later guarded
attempt removes it. Corrupt completed cache content is rejected; rebuilding requires
removing that derived cache while no builder holds its exclusion.

There is no native cache-management UI yet. Use this opt-in path for isolated trials;
it is not the finished warm-start experience. The next acceleration step still needs
to address the remaining guest boot time, with one-use prewarming or a separately
validated faster guest boot path. Independent memory forks remain unproven.

## Reproduce and verify

```sh
python3 tools/benchmark-prepared-workspaces.py \
  --binary target/release/deskvm \
  --template /absolute/path/to/debian-base.qcow2 \
  --output /absolute/path/to/new-comparison.json

python3 tools/check-prepared-seed.py

python3 tools/test_prepared_os.py \
  --binary target/release/deskvm \
  --template /absolute/path/to/debian-base.qcow2 \
  --output /absolute/path/to/new-fault-results.json

# Use a Python environment with the MCP dependencies installed.
python3 integrations/mcp/check_mcp.py \
  --binary target/release/deskvm \
  --template /absolute/path/to/debian-base.qcow2 \
  --prepared-os
```

The fault fixture checks concurrent construction, independent identities and writes,
read-only enforcement, same-size corruption, duplicate configuration, failed import,
interruption before and after the sealing receipt, and expiry during construction.
It also parks a clone, deletes the global cache and verifies that Resume retains its
boot, in-memory readiness marker and files. Invalid seed trials deliberately wait for
the normal bounded startup failure. The fixture preserves a read-only cache snapshot
beside its report for stopped-filesystem inspection; this is an intermediate test file.

The ordinary lifecycle suite can also run with `DESKVM_PREPARED_OS=1`. The separate
development checkpoint probe's forced command-teardown fixture edits cloud-init
`user-data`; that specific fault mode has not been adapted to prepared seeds.

The MCP fixture explicitly passes the opt-in setting through the SDK transport. It
passed discovery, independent real guest calls, guest exits versus deadlines, invalid
input, cancellation before initial preparation and after use, and server-crash cleanup.

Systemd documents both [generic-image machine-ID initialization](https://www.freedesktop.org/software/systemd/man/latest/machine-id.html)
and [random-seed writes during shutdown](https://www.freedesktop.org/software/systemd/man/latest/systemd-random-seed.service.html).
The sealer accounts for those writes; a pre-shutdown unlink alone is insufficient.
