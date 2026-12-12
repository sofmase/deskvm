# Clean starts for dedicated apps

Choose **Open a separate browser** for a new sign-in. Choose **Open** on an existing workspace to return to that sign-in. The Dock shortcut targets the same machine. A new browser always gets a different VM, even when its name and starting site match.

## What happens on first use

1. DeskVM needs the pinned [Debian desktop image](DEBIAN-IMAGES.md). The first preparation verifies the compressed source and expands it into a clean desktop disk. It includes the terminal.
2. A release with the bundled Firefox runtime prepares a second disk once. An offline worker boots a copy of the clean desktop and installs the verified Debian packages from the bundle. The worker has no owner seed, project, user disk, shared folder, external network relay or vault connection. It never starts a signed-in session.
3. Before shutdown the worker clears cloud-init state, machine identity, SSH host keys and random seed. Publication requires natural shutdown, a matching one-use completion record, the expected disk size and a checksum. The temporary seed, platform identity and serial log stay out of the published base.
4. DeskVM uses an APFS clone of the selected read-only base for each new app. It then grows the private disk as needed and creates a fresh platform identity, network address, SSH key and first-boot configuration. Settings and sign-ins persist on that app's own VM.

The first build can take tens of seconds after the download. A warm **create** can finish well before a usable **window** appears. Booting Linux, the graphical session and Firefox still takes several seconds. No guest memory, cookies or active processes are forked.

## Scope and maintenance

- Put the DeskVM root on APFS. Allow at least 10 GiB of free space for preparation plus the downloaded image and space for changed data. Each 8 GiB base has a logical size distinct from the space allocated by APFS.
- A new general VM created from Quick Launch also starts from a clean base. Selecting Firefox on an existing general VM keeps that VM. A build without the bundled pack uses the desktop base and its usual on-demand package installer. Other apps keep their existing installation paths. Extra fonts may require a separate install.
- The raw desktop and Firefox caches live in `.cache/prepared-app-desktop-v1` and `.cache/prepared-app-firefox-v1`. Source identity, image pin, app kind and the Firefox recipe determine reuse. Changed source inputs are verified again. A changed prepared disk must match its saved digest. Failed verification stops creation. To rebuild a damaged derivative, quit DeskVM and move only the affected cache directory aside. Never copy in a user disk.
- Updates affect future forks. Update existing guests separately through Debian package management. The bundled Firefox version is fixed by the release. Check it against your browser update policy before using a sensitive account.
- The host remains trusted. A local receipt detects damage and is under the Mac owner's control. Browser internet access belongs to the resulting VM. The preparation worker's offline policy applies only to that worker.
- [Light workspaces](PREPARED-COMMAND-OS.md) share the cache publication and verified clone implementation. Their guest accounts, execution policies, runtime and cache directories stay separate. Personal vaults keep their dedicated provisioning path.

## Reproduce the disk checks

Use a test Mac with virtualization enabled, a release app with the bundled Firefox pack, and the verified desktop image. The test uses its own temporary root.

```sh
python3 tools/test_prepared_apps.py /Applications/deskvm.app/Contents/MacOS/deskvm --image /path/to/deskvm-debian13-desktop-v2-arm64.qcow2
```

The test overlaps two first requests, measures a later create including its shortcut, checks private writes and distinct identities, and rejects damaged inputs. For launch timing, measure separately from opening a new shortcut to its first reported window. This does not measure navigation or website readiness.
