# Install the Debian images

DeskVM normally downloads each pinned image when first needed. When GitHub restricts access, anonymous downloads can return 404. Use an authorized browser to download the official file, then import it on your Mac. DeskVM does not need a GitHub token. The disk image for the app and the Debian guest images are separate downloads.

| What you want to run | GitHub release | File |
| --- | --- | --- |
| Commands, offline Development, paired jobs without a browser | [Debian base](https://github.com/sofmase/deskvm/releases/tag/debian-template-2) | `deskvm-debian13-base-arm64.qcow2` |
| Quick Launch, personal apps, browser workspaces and the handoff demo | [Debian desktop](https://github.com/sofmase/deskvm/releases/tag/debian-template-4) | `deskvm-debian13-desktop-v2-arm64.qcow2` |
| Intel Mac, experimental: desktop apps, instead of the row above (only Terminal tried) | [Debian desktop x86-64](https://github.com/sofmase/deskvm/releases/tag/debian-template-amd64-1) | `deskvm-debian13-desktop-v2-amd64.qcow2` |

The other files are for Apple silicon. There is no x86-64 base image yet.

1. Download the appropriate `.qcow2` file. Keep your account sign-in in your browser.
2. Open DeskVM. Choose **VMs → Install Debian Image…**, select the file and click **Verify & Install**. Wait for **Debian image ready**. Repeat for the other image if needed.
3. Retry the workspace. A development release that bundles the Firefox runtime still needs the desktop image for Firefox.

The installer checks a private staged copy against the same byte count and SHA-256 used by the automatic download. It publishes the verified copy in the selected Library and leaves existing files and running VMs alone. A partial download, wrong digest, symlink or conflicting cached image fails closed. Keep space for a temporary copy. The original download remains in your chosen folder.

## Terminal and owner API

```sh
deskvm debian-image list
deskvm debian-image import "$HOME/Downloads/deskvm-debian13-base-arm64.qcow2"
deskvm debian-image import "$HOME/Downloads/deskvm-debian13-desktop-v2-arm64.qcow2"
```

`list` reports the expected filenames, URLs, lengths and SHA-256 values for this installed version. `deskvm api debian-image list` and `deskvm api debian-image import FILE` return the local owner envelope. Check `exit_code`. Configure `DESKVM_ROOT` to match the intended Library when using a nondefault location. The agent MCP interface cannot import arbitrary Mac files.

If access is denied, request the official files from the repository administrator or use an approved internal distribution channel. Keep the application pins intact. The installer does not change repository visibility, log in to GitHub or start a VM.
