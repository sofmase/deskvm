# DeskVM

Run Linux apps on your Apple silicon Mac. Give your coding agent a Linux VM of its own, open the same workspace when it needs a hand, and return control to the original conversation.

[Download for Apple silicon](https://github.com/sofmase/deskvm/releases) · [User guide](docs/GUIDE.md) · [Agent skill](skills/deskvm/SKILL.md)

![DeskVM Library showing two agent workspaces and a checkout question waiting for a person](docs/images/workspace-handoff.jpg)

## Try it on your Mac

1. Open the Apple silicon DMG, drag **deskvm.app** to **Applications**, and launch it. The release notes give the signing status for each build.
2. Choose **Quick Launch → Terminal**. DeskVM downloads Debian on first use and opens a shell in the guest.
3. Run `uname -sm`. On an Apple silicon Mac the guest prints `Linux aarch64`. Reopen the VM from the Library to return to your files.

Quick Launch also offers Linux apps such as Firefox. Open a full desktop when you want one. Personal VMs support snapshots, disk clones and per-VM networking. [Personal VM guide](docs/GUIDE.md#debian-quick-launch)

**Quick Launch → [your VM] → Mac Apps** lets you save a Linux app as a Mac shortcut. Firefox in your work VM and Firefox in your personal VM get separate Dock icons and ⌘Tab entries. Opening either shortcut starts or resumes the right VM. [Mac app shortcuts](docs/MAC-APPS.md)

## Give an agent a VM

Choose **VMs → Install Terminal Command**. In a build with agent workspaces, try one command from your Mac.

```sh
deskvm sandbox run -- uname -sm
# Linux aarch64
```

This starts a disposable Debian guest. It runs offline, has no Mac directory mounted, and discards its disk when the command finishes. The **dev.26** DMG includes personal Mac apps and [Craterline](docs/GUIDE.md#craterline). For the shared agent workflow pictured above, use a release that lists agent workspaces or build this checkout. [Build instructions](docs/GUIDE.md#build)

For work that spans several turns, pair a harness with an approved project and let it acquire a retained workspace. For example, an agent can change a checkout page, open it in Firefox, and ask you which receipt to use. In **Agent workspaces**, select its chat, take control, make the choice, and return it with a note. The agent can continue with the same files and browser window. You can also [keep the VM for yourself](docs/GUIDE.md#leave-time-for-a-person-to-finish) and review its patch before deletion. Forks start independent guests from an approved disk baseline. [Retained workspace setup](docs/GUIDE.md#retained-workspaces-over-mcp)

Working with multiple agents? [Save a project template](docs/WORKSPACE-TEMPLATES.md) to give a reviewer read-only files and a builder a writable copy of the same version. Each gets its own VM and permissions.

## Install the agent skill

The built-in installer requires a build that lists **agent skill installation** in its release notes, or this source checkout built with `./build.sh`. The dev.26 DMG predates `deskvm skill`. Run `deskvm skill show` to verify your binary supports it.

From your project directory, install the skill bundled with your DeskVM build. It uses Node.js 22.20+ and the Vercel `skills` CLI. In a recognized agent environment the installer can select that harness automatically.

```sh
deskvm skill install
```

Use `--global` to install for your account, or select harnesses directly.

```sh
deskvm skill install --global --agent claude-code --agent codex --yes
```

You can also install the skill directly from GitHub in your project.

```sh
npx skills add sofmase/deskvm --skill deskvm --copy
```

For a custom harness, `deskvm skill install --dir /path/to/skills` installs an offline copy. The skill teaches the calling harness how to use DeskVM. Pairing a project and configuring MCP are separate setup steps. [Agent setup and supported installers](docs/AGENT-SETUP.md)

## How it works

DeskVM is a native Rust app built on Apple’s Virtualization.framework. Personal VMs can share a clipboard, folders and network with the Mac according to their settings. Agent workspaces use a separate profile. The host pairs a project and sets resource, network and lifetime limits. The harness keeps its chat and model credentials on the host.

[Command reference](docs/GUIDE.md#command-line) · [Project copies and patch review](docs/GUIDE.md#give-a-harness-a-reviewed-project-copy) · [Roadmap](ROADMAP.md) · [MIT license](LICENSE)

The bundled networking helper includes a patched copy of gVisor TAP under Apache-2.0. [Third-party license](net/third_party/gvisor-tap-vsock/LICENSE)
