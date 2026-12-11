# Phase 3 remaining work

This December 11 completion audit preserves the original plan. The core external-harness VM tools, retained workspaces, human handoff, independent disk copies, comparison, saved reviews, queues and offline Park/Resume have substantial implementation and runtime evidence. Normal personal resume also passed on the unlocked Mac. The whole Phase 3 plan is not complete.

## Acceptance gates

1. In a fresh isolated library, complete native pairing/folder/runtime selection, an actual chat run-link click, physical keyboard/mouse handoff to the same Firefox window and back, and native Save acceptance/cancellation while a sibling job remains unaffected. Current native pairing is Offline-only; outbound host/proxy setup uses the CLI and must be disclosed.
2. Exercise the personal failed-resume dialog with a controlled failure, preserved recovery set, saved and unsaved work, cancellation and explicit file recovery. Use only a fixture VM.
3. Establish the stated guest-root boundary using harmless host canaries and a failed proxy: Mac/LAN, unapproved destinations, cross-session access, clipboard absence, host-file/export boundaries and stale control. The new [root-boundary fixture](WORKSPACE-ROOT-BOUNDARY.md) establishes the bounded IPv4 Mac-loopback-alias/LAN canary, listed vsock-port, host-file/environment/share and scoped HTTPS subset, including a failed proxy. Clipboard/export/stale-control coverage and untested configurations remain open. Missing evidence is not a discovered escape.

## Implementation gaps

- Interrupted-file recovery now has a local implementation and bounded real-VM evidence: clean boot followed by hotplug of a private CoW disk, owner-only review/export, confirmed worker retirement, original-disk preservation and unchanged unknown outcomes. [Recovery journey, contract and remaining acceptance](WORKSPACE-FILE-RECOVERY.md). Native Recover/Save interaction and the listed finer interruption cases remain open.
- Bounded incremental retained-command output, reconnect/cursors and cancellation without leaking private human output to stale clients.
- Explicit harness task status with attribution/freshness, attention-first requests and notification/inbox behavior. Idle Ready is not task completion.
- Separate run/help deadlines and workspace deletion, permitted bounded Extend/Keep choices and export/expiry behavior. Independently retained patch results already exist; they do not retain the whole VM.
- Stage 3 reusable project templates and richer profiles with effective-policy review, named environment/dependency versions and fresh grants. Static prepared OS caching is not the template user journey.

## Bounded experiments

Independent memory forks, prewarming, direct Linux boot, Ignition and the initial latency targets are optional investigations, not Stage 1/2 shipping gates. The warm-fork plan explicitly accepts an inconclusive result and independent fresh disk copies. Guest-installed agents, a generic credential broker and an E2B-compatible SDK are not required first integrations. The external harness remains the primary caller.

The [detailed independent audit](../../../outputs/DeskVM-Phase-3-Completion-Audit.md) links each finding to source and the [user journeys](../../../outputs/DeskVM-Phase-3-Design.md). Complete the root-boundary evidence and physical walkthrough, then recovery and progress/attention; keep retention and templates/profiles visible until implemented. The [direct-boot study](DIRECT-BOOT-EXPERIMENT.md) is archived without changing the verified app.
