# Omarchy Desktop pilot template

The pilot uses the ARM64 factory in [Try Omarchy v1.5.0](https://github.com/omacom/try-omarchy/releases/tag/v1.5.0).
DeskVM verifies each of the four release parts and the decoded 20 GiB factory
before applying this directory's small, gzip-compressed page delta. The full
factory is fetched on demand and isn't part of the DeskVM DMG.

The delta adds the systemd drop-in and the provisioning script alongside it.
The script supplies defaults to Omarchy's own pinned provisioning functions,
following [the upstream desktop test](https://github.com/omacom/try-omarchy/blob/v1.5.0/guest/tests/desktop/provision-seeded.sh).
Each VM gets its own password at first boot. DeskVM passes its SSH public key
through the read-only metadata share, and the guest disables SSH password and
root login.

## Regenerate the delta

In a throwaway Linux VM, use a sparse copy of the verified factory disk. Attach
the copy with `losetup --find --show --partscan` and mount its second partition
with `mount -o subvol=@ DEVICE MOUNTPOINT`. Install the two files from this
directory in the mounted copy:

| Source | Guest path | Mode |
| --- | --- | --- |
| `deskvm-provision-owner` | `/usr/local/sbin/deskvm-provision-owner` | 0755 |
| `90-deskvm-provision.conf` | `/etc/systemd/system/omarchy-provision-owner.service.d/90-deskvm-provision.conf` | 0644 |

Unmount and detach before running
`python3 make-delta.py ORIGINAL SEEDED try-omarchy-v1.5.0-deskvm-v1.delta.gz`.
The generator checks the original image's SHA-256. A format or provisioning
change needs a new cache key in `src/omarchy.rs` so existing VMs keep their own
disks and new VMs get the updated template. Test a fresh boot after regenerating.
