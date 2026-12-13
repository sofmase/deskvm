# Clean starts for dedicated apps

Choose **Browser** for a new sign-in. Choose **Open** on an existing workspace to return to that sign-in. The Dock shortcut targets the same machine. A new browser always gets a different VM, even when its name and starting site match.

## What happens on first use

1. DeskVM needs the pinned [Debian desktop image](DEBIAN-IMAGES.md). The first preparation verifies the compressed source and expands it into a clean desktop disk. It includes the terminal.
2. A release with the bundled Firefox runtime prepares a second disk once. An offline worker boots a copy of the clean desktop and installs the verified Debian packages from the bundle. The worker has no owner seed, project, user disk, shared folder, external network relay or vault connection. It never starts a signed-in session.
3. Before shutdown the worker clears cloud-init state, machine identity, SSH host keys and random seed. Publication requires natural shutdown, a matching one-use completion record, the expected disk size and a checksum. The temporary seed, platform identity and serial log stay out of the published base.
4. DeskVM uses an APFS clone of the selected read-only base for each new app. It then grows the private disk as needed and creates a fresh platform identity, network address, SSH key and first-boot configuration. Settings and sign-ins persist on that app's own VM.

The first build can take tens of seconds after the download. A warm **create** can finish well before a usable **window** appears. Booting Linux, the graphical session and Firefox still takes several seconds. No guest memory, cookies or active processes are forked.

## Get ready before you need the window

In **Workspaces**, select a Browser or Terminal instance and choose **Details → Prepare in background**. This boots just that instance. Wait for **Ready**, then choose **Open**. The desktop connection is ready at that point. Opening an app and loading a site still take time. A running instance uses memory and its configured network until you stop it. An existing instance may have saved sessions or startup programs. Use a fresh instance for a clean start. A suspended instance needs an explicit resume.

The local owner can run `deskvm workspaces warm VM` with the Mac app open. Poll `deskvm workspaces show ID` for `app_ready`. A warm request never restores another VM's memory.

## Trace a disk

Open **Details → VM storage** or expand **Advanced → Virtual machines → Workspace VMs**, select a VM and choose **Storage → Related VMs**. The same records are available under `deskvm workspaces storage [VM]`. Prefix the commands with `deskvm api` in place of `deskvm` for the owner API. The view omits vault VMs.

- **Same setup** (`same_definition`) means the same workspace definition. Two different setups can start from the same prepared disk recipe (`same_base`). There is no running parent VM in that case. A cache rebuild may produce a different disk with the same recipe.
- **Direct clones** record the source machine ID by digest. A source can be renamed. If it disappears or the identity is ambiguous, a matching name alone is insufficient. These clones may carry user files and logins. Older disks with no creation record show an unknown origin. Records describe creation, not current contents or an access boundary.
- **Private** counts bytes specific to this disk file when the filesystem reports them. Allocated space includes shared blocks. Avoid summing it across instances. Capacity is the size the guest sees. None of these measures includes the whole VM directory or predicts the space freed by deleting a VM.
- For an agent instance, `forked_from` in the workspace list identifies a recorded project fork. Agent runs are separate from this inventory of persistent VM disks.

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
