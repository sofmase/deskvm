# Bounded guest-root isolation evidence

Verified December 11 against the unchanged `c8608cb` executable (SHA-256 `79af50069a8da76e76851f45dd633f48a1075cc90646c49ab4726baed3963ccc`). This is evidence for the specified probes, not certification of every guest-root attack or completion of the full hardening gate.

`tools/test-workspace-root-boundary.py` injects `tools/fixtures/workspace_root_probe.py` only into its own disposable seed. The observer has UID 0, effective capabilities and NoNewPrivileges disabled; it can create a real TCP connection and a private root file inside Linux. The production command runner is unchanged and still uses UID 1000 with no access to that private root file. No root observer is included in product images.

## Passed runtime checks

| Configuration | Evidence |
| --- | --- |
| Connected personal fixture VM | The identical root function, static `192.168.127.2/24` route and permanent gateway neighbors reach the actual Mac loopback alias (`192.168.127.254`) and the Mac's LAN IPv4 address. Both TCP and acknowledged UDP succeed. This is the positive control. |
| Ordinary Offline workspace | The same root routing changes cannot reach either host canary. The report records a one-second host observation period after the probes and rejects negative-tag traffic again at the end. Root cannot see the listed host-private files, pairing key or broker path; no virtiofs/9p mounts/devices or guessed share tags exist, and the host-only environment canary is absent. Host vsock ports 22/7100/7101/7110/7111 reject connections. |
| Prepared Offline workspace | The same connected positive control and root network/file/environment/share/port checks pass. Prepared mode remains opt-in. |
| Approved HTTPS command workspace | Only scoped port 7110 is present among those probes. Direct root requests bypassing the guest relay still require the host ticket and destination. Forged and wrong-host requests produce no proxy ingress. While A holds an approved transfer, B rejects A's ticket with the scope-denial error and successfully uses B's own grant. Truncated origin data and a stopped configured proxy fail closed. Root route changes afterward still cannot reach the host canaries. |

All fixture roots were retired. The app rebuild and all 59 Rust tests passed; the executable hash is unchanged. The requested adversarial review accepted the final fixture within this scope.

## Evidence corrections and limits

The first network probe used a non-working invented gateway; it was superseded and is not isolation proof. Review also required proxy ingress/error capture before validation, a meaningful sibling positive control, acknowledged UDP and an observation boundary, and cleanup/reporting for setup failures. Controlled missing-LAN, malformed-proxy and missing-template faults verify those reporting paths.

The command tests do not cover browser devices or input. The Offline Firefox checks below add evidence for that profile. IPv6, arbitrary modified display traffic and other network configurations remain outside these results.

## Reproduction

Use a Python environment with `cryptography`, the pinned base and desktop images, and the verified Apple-silicon executable:

```sh
python3 tools/test-workspace-root-boundary.py \
  --binary target/release/deskvm --template /absolute/path/to/base.qcow2 \
  --desktop-template /absolute/path/to/desktop.qcow2 \
  --output /absolute/path/to/new-report.json
```

Repeat with `--prepared` for the prepared Offline path. The test touches only its generated library and local canaries. The network proxy serves test TLS data locally; it does not send origin requests to the internet. The host resolves the approved test hostname as in the normal broker path.

The [test fixture](../tools/test-workspace-root-boundary.py) writes the results to the requested output file. Remaining work stays in [Phase 3 completion](PHASE-3-COMPLETION.md).

## Offline Firefox and owner actions

The [owner fixture](../tools/test_workspace_owner.py) runs a one-shot observer as root during provisioning of its disposable VM. It adds a file link, directory link and ordinary file to a synthetic project. It uses the same packaged app and harness transport as a normal managed workspace.

Two isolated runs on `255b0f5` confirmed that the managed bridge reported `clipboard=none`, with no named virtio console port. Firefox copied and pasted a generated selection locally while the Mac pasteboard change count stayed fixed. The test never retrieved or replaced the Mac clipboard contents. A concurrent change invalidates the observation.

Review rejected the two links. After their removal, only the owner exported the exact single-file patch to a new file. The existing destination and the original Git tree stayed unchanged. Takeover, return and Keep blocked obsolete input, observation and writes. Keeping the VM also rejected harness requests carrying the current version. End retired the VM and released capacity.

Run with the same command and desktop images used above, the matching Firefox runtime and a new output file.

```sh
python3 -B tools/test_workspace_owner.py --repo . \
  --binary target/release/deskvm.app/Contents/MacOS/deskvm \
  --template /absolute/path/to/base.qcow2 \
  --desktop-template /absolute/path/to/desktop.qcow2 \
  --browser-pack /absolute/path/to/workspace-browser-v2.tar \
  --output /absolute/path/to/new-owner-report.json
```
