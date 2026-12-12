# Recovering saved files from an interrupted workspace

In the Library, choose **Open** or **Review** beside the interrupted run in **Workspaces**, then select **Recover saved files…**. It collects a patch for the Mac owner without resuming the interrupted guest or replaying its commands. This is a file-recovery increment; physical native acceptance and the rest of Phase 3 remain open.

## Human and harness journey

1. The harness reconnects and sees that the workspace is interrupted. A command with an ambiguous outcome remains `unknown`; retrying its identifier cannot execute it again. The harness can explain the situation in its existing chat and direct the person to that run in the Library.
2. The person chooses **Recover saved files…** and confirms the scope. Recovery includes saved project files only. RAM, browser state and unflushed writes are absent.
3. DeskVM first confirms worker retirement. A surviving original worker or another recovery attempt causes a clear busy response. Recovery uses the same per-library VM/RAM admission as other agent work and respects its queue.
4. A clean, offline command VM boots without the interrupted disk. After checking its fresh nonce and actual mounted root identity, DeskVM attaches a private copy of the interrupted disk through USB storage. The trusted service mounts its explicit project partition read-only. Journal replay can change only that private copy.
5. The person reviews the patch and chooses **Save patch…** or **Close**. Saving exports the displayed bytes; it does not apply them to the original project. Recovered captures do not offer Keep-and-stop, resume, or ordinary guest tools. The original interrupted disk remains until explicit End, revocation, or expiry.

The harness does not receive a renewed lease or automatic recovery authority. Recovered reviews are owner-only and temporary; reopening the broker clears them. The owner can explicitly recover again while the interrupted workspace remains available.

## Safety and lifecycle contract

- A durable Ready-disk receipt identifies the original working disk or the exact successfully resumed attempt. Starting a restore or a new Park does not advance it. A missing authoritative disk produces an error, never a fallback to an older checkpoint. Older sessions use conservative complete-event-history evidence.
- Cloning uses macOS `clonefile` with failure propagated. Recovery requires CoW support and macOS 15+ USB hotplug. The guest checks its root device by major/minor and virtio ancestry, then checks root identity, boot ID, source identity and read-only mount flags again around export.
- The clean command image has no desktop automounter; recovery rejects unexpected swap, removable storage, or installed storage-autoactivation helpers. It ignores the source's labels, fstab, EFI partitions and executable contents. The exporter runs as the restricted workspace user with isolated Python imports.
- Missing roots, unreadable subtrees, symlinks, special files and bounds violations fail the entire capture. Limits remain 4,096 regular files, 4 MiB per file, 32 MiB uncompressed and 6 MiB compressed archive; source disks are bounded to 16 GiB.
- Scratch has a conservative storage reservation and durable parent directories. The recovery child and trusted preparation descendants retain source/capacity exclusions. An independent watchdog kills their owned process group on broker EOF or timeout. Cleanup and publication require fresh worker-exclusion acquisition after retirement; unresolved retirement preserves scratch and its charge.
- Lost/version/expiry/revocation checks precede publication and follow export staging. Recovery cannot finalize a workspace. Ending access intentionally authorizes normal disk cleanup after workers retire.

## Verification and remaining acceptance

The seven-scenario real-VM suite covers original-disk recovery; recovery after two Park/Resume cycles; a held original worker; concurrent recovery rejection; broker EOF during blocked preparation; unreadable and symlink capture rejection; and End/revoke/expiry during preparation. Successful captures preserve the original disk hash and an old guest startup counter, retain unknown operation outcomes, export exact bytes and reject Finalize and stale exports. Every fixture root retired.

The final export authorization helper is also tested with End, revocation and expiry after a patch has already been staged. A filesystem/journal test covers orphan reservations with missing scratch ancestors. These tests do not substitute for physical native interaction.

[Park and Resume acceptance](../tools/test_workspace_lifecycle.py) stops an actual restore after its disk appears and invalidates the isolated checkpoint. On restart, the previous Ready receipt still refers to a retired disk. Recovery refuses to substitute the interrupted attempt, creates no review and leaves the files for explicit cleanup.

[Storage fault acceptance](../tools/test-workspace-file-recovery.py) runs with `--mode storage-faults`. It checks restart cleanup with and without a completed APFS clone, a real clone permission error, a FAT EFI volume placed in the first partition and a deliberate interruption after the guest verifies its read-only ext4 mount. All failed attempts release their VM and scratch reservations and create no review. A clean retry exports the exact recovered patch. The clone-boundary states in this mode are reconstructed while the broker is stopped.

### Stop the broker during a real APFS clone

On Apple silicon with APFS, macOS 15 or later, and the pinned Debian image, run this from the source checkout. Choose a new report path.

```sh
python3 -B tools/test-workspace-file-recovery.py --mode clone-interruption \
  --binary target/release/deskvm.app/Contents/MacOS/deskvm \
  --template /absolute/path/to/base.qcow2 \
  --work-dir /tmp/deskvm-recovery-qa \
  --report /tmp/deskvm-recovery-qa/clone.json
```

The [fixture](../tools/check_recovery_clone.py) works only on its own temporary Library. It writes a guest document, interrupts an unrelated command, waits for the VM worker to retire and hashes the disk. It then gives that test disk 16,500 small host extended attributes to lengthen the clone. The guest bytes stay unchanged. Three control copies establish the local timing range. There are no hooks or delays in the app.

The fixture sends SIGKILL to its own broker. A passing trial requires the clone's APFS metadata timestamp to precede the signal by at least one millisecond. The attempt directory's kernel write event must still be absent one millisecond after the signal and arrive later. The only file allowed in that directory is the completed private clone. A missed timing window fails the test. The times measure the request to terminate the process and the observed filesystem events. They do not imply that APFS aborted the atomic operation.

On the packaged `94df734` app, the destination received its metadata timestamp 23.989 ms after the attempt directory notification. The signal was sent at 30.748 ms. The directory event queue was still empty at 32.048 ms and the new file notification arrived at 51.865 ms. The clone and the original had identical contents and separate inodes. The broker exited by signal. Restart cleared the real orphan reservation and scratch files with no saved review. A new owner request recovered the files, kept the interrupted command outcome unknown and exported the exact patch. The fixture then retired its test Library.

[Native export and recovery](../tools/test_native_recovery.py) exercised the integrated Library, the recovery scope confirmation and the actual macOS Save panel. Cancel left no file. Both live and recovered exports matched the same displayed 219-byte patch. Canceling recovery kept the original disk intact. The test requires an unlocked Mac, Accessibility access for System Events, English dialog labels and an explicit `--export-dir` matching the system Save directory. It refuses existing names and moves each verified fixture patch back into its temporary root. Physical input by a person remains separate. [Full acceptance checklist](PHASE-3-COMPLETION.md)
