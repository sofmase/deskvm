# Direct Linux boot experiment — completed, not integrated

Production base: `c8608cb796ec115b3874fe9dfed0c4ceaee9e519`. Isolated prototype: `e1fc9f503892adf44906e94c77ea690526c2afd2`. The imported base tree was verified identical. The current verified app is unchanged.

On Apple M5 / 24 GiB / macOS 26.6.2, identical prepared Debian disks, stock kernel/initrd, 2 vCPUs / 2 GiB and a 256 KiB project gave the following results. All 122 guest launches completed; each endpoint has 20 subsequent trials per path, with the first preseeded-cache invocation reported separately.

| Useful-work endpoint | Prepared EFI p50 / p95 | Direct Linux p50 / p95 |
| --- | --- | --- |
| One command | 1.973 / 2.049 s | 1.468 / 1.649 s |
| Both independent copies | 2.049 / 2.119 s | 1.621 / 1.688 s |

Private boot-file copying/hashing, acquisition and policy/project readiness are included. Download, cache construction, manual extraction and model inference are excluded. No VM is prewarmed. Browser readiness and initial preparation cost were not measured here.

The direct format includes private kernel/initrd/descriptor files and a separate compatibility marker. Two Park/Resume cycles preserved the same live memory after broker replacement, global cache/artifact removal and library relocation. Corrupt boot components were rejected before restore. An actual previous-production EFI save resumed while the direct flag pointed to a nonexistent directory. Security probes observed KASLR/AppArmor, SSH exclusion, fresh random samples and unchanged runner restrictions; they are not the full guest-root boundary acceptance test.

**Decision:** preserve the measured option and stop the bounded experiment here. Do not ship the trusted-fixture parser. Production integration needs a builder-only bounded export channel, nonce-bound clean shutdown with closed attachments, strict typed image/recipe/root/release/hash metadata, a fixed derived command line, atomic cache publication, private verified workspace files and an explicit final checkpoint/device format. Preserve old EFI saves and immutable attempt validation. This is optional acceleration and does not block the core journeys.

The [study package](../../../outputs/DeskVM-Direct-Boot-Study/README.md) contains the exact source, patch, raw trials, compatibility and security records, extraction record and SHA-256 manifest. The prior verified [Prepared Boot Preview](../../../outputs/DeskVM-Prepared-Boot-Preview/README.md) remains the runnable artifact. Remaining product work is tracked in [Phase 3 completion](PHASE-3-COMPLETION.md).
