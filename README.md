# DeskVM

[Delivery board](WORK.md) · Requests, acceptance checks and remaining work

**Give each task a place to work.** Open a browser with its own sign-in, let an agent build a feature from reviewed copies, or step in when it needs you. Everything starts in **Workspaces** on your Mac.

A **workspace** is a reusable definition. An **instance** is one use of it. Open an existing instance to continue with its files. Start a fresh one to keep tasks apart. A shared definition carries settings, with access decided separately.

[First steps](docs/FIRST-STEPS.md) · [Configure a workspace in code](docs/WORKSPACES.md) · [Use an agent](docs/AGENT-START.md)

| I want to… | Start here |
| --- | --- |
| Ask my agent to run a task in Linux | [Connect Codex or Claude Code](docs/AGENT-START.md) and try the offline demo |
| Build a feature across repositories | [Choose development folders](docs/DEVELOPMENT.md) and review their latest commits together |
| Connect a local vault for one run | [Choose records in the vault VM](docs/LOCAL-VAULT.md) and confirm each new lease |
| Authenticate reads without giving the command the actual key | [Set up Brokered access](docs/BROKERED.md) and check Run details → Access history… |
| Reuse a setup across projects | [Draft, export and compare](docs/PORTABLE-SETUPS.md) before granting access |
| Give a trusted command an environment variable or file | [Add Direct access](docs/DIRECT.md) with a per-run decision |
| Let a test read a private package | [Configure a named read](integrations/access/DEVELOPMENT.md) and approve it from Run details |
| Keep an admin login separate | [Create a dedicated browser](docs/PERSONAL-WORKSPACES.md) and sign in only there |
| Share a setup with a teammate | [Save a profile](docs/WORKSPACE-PROFILES.md) with the purpose and limits. The recipient creates a fresh workspace |
| Use one login or share one health result | [Deliver a personal login](docs/PERSONAL-VAULTS.md) or [enroll an independent service check](integrations/access/README.md) |

A profile describes the task. Access policy decides who may do what. Sharing a profile never shares a login or a grant. The Mac remains trusted. This open source preview needs no DeskVM cloud account. [What's available and what's planned](docs/WORKSPACE-ROADMAP.md)

[Download for Apple silicon](https://github.com/sofmase/deskvm/releases) · [User guide](docs/GUIDE.md) · [Agent skill](skills/deskvm/SKILL.md)

Each workspace has [one manifest](docs/WORKSPACE-MANIFEST.md). Switch between **Visual** and **Code**, or ask a native agent for a change. Review each agent read and save on your Mac. Existing instances and grants retain their original settings. Try the [sample template](docs/examples/manifest/workspace.json) with [an alternate set of values](docs/examples/manifest/values.json).

For faster opening, [prepare one instance in the background](docs/PREPARED-APPS.md#get-ready-before-you-need-the-window). Its VM runs until stopped. Advanced storage details show which workspaces share a clean base and how much space is private.

## When the agent needs you

> Total November’s invoices. Let me choose the account.

Open **Review** to read the question. **Take control** pauses the agent’s view, input and new commands. Make your choice, then **Return to agent** to continue in the same window.

| The agent waits for a decision | The agent finishes the report |
| --- | --- |
| ![A monthly report asking the user to choose a sample account](docs/images/workspace-request.png) | ![The same local demo after handback, showing a total of $4,280](docs/images/workspace-report.png) |

This [local example](tools/test_workspace_journey.py) uses fictional accounts. The page can retain anything you type. Keep real logins in a separate browser and check [handoff limits](docs/WORKSPACES.md#take-over-then-return).

## Start with your coding agent

Launch DeskVM and choose **Settings → Agent connections → Install plugin…**. Select Codex or Claude Code and open a fresh chat. Ask “Use DeskVM to run uname -sm in Linux” or “Start the DeskVM handoff demo and let me open Firefox first.” The plugin includes the native MCP server and skill. Scratch work needs no project or key. You review a commit before any local files enter a workspace. [Getting started](docs/AGENT-START.md)

## Try it on your Mac

**First launch with private GitHub access.** Anonymous image downloads can return 404 while the repository is private. Download the [matching Debian image](docs/DEBIAN-IMAGES.md) with your authorized account and choose **VMs → Install Debian Image…**. The app verifies the pinned SHA-256 locally. No GitHub login is required by DeskVM.

1. Open the Apple silicon DMG, drag **deskvm.app** to **Applications**, and launch it. The release notes give the signing status for each build.
2. Choose **Quick Launch → Terminal**. DeskVM downloads Debian on first use and opens a shell in the guest.
3. Run `uname -sm`. On an Apple silicon Mac the guest prints `Linux aarch64`. Reopen the VM from the Library to return to your files.

Quick Launch also offers Linux apps such as Firefox. Open a full desktop when you want one. General-purpose VMs support snapshots, disk clones and per-VM networking. [Personal VM guide](docs/GUIDE.md#debian-quick-launch)

**Quick Launch → [your VM] → Mac Apps** lets you save a Linux app as a Mac shortcut. Firefox in your work VM and Firefox in your personal VM get separate Dock icons and ⌘Tab entries. Opening either shortcut starts or resumes the right VM. [Mac app shortcuts](docs/MAC-APPS.md)

## One Mac, two browsers

The first setup prepares a [clean app disk](docs/PREPARED-APPS.md) on APFS. New browsers and terminals each boot a private copy. Reopen the same shortcut to keep your work.

Open **Workspaces** or **Quick Launch → Manage Workspaces…**. Choose **New Workspace…** if you already have one.

| Task | First action | Next time |
| --- | --- | --- |
| Separate a sign-in | Choose **Browser** and name it. | Open the Mac shortcut. Choose **Details → New instance…** for a clean start. |
| Keep a Linux shell | Choose **Terminal**. | Open it to keep working on the same disk. |
| Ask an agent for a feature | Install the plugin once. Ask it to create a workspace and let you review the files. | In that chat, ask for a fresh instance of the same setup. |
| Reuse an approved project | Choose **Agent**, select folders, optionally check **Set up secrets and network**, then review. | Choose **Use in chat…**. Paste the request with your task and confirm on the Mac. |
| Answer a request | Choose **Review**, then **Take control** if needed. | Return the same session to the agent only when ready. |

**Settings** holds secrets, connections, saved setups and activity. **Advanced → Virtual machines** keeps the original VM controls. [How access works](docs/WORKSPACES.md)

Choose **Quick Launch → New Dedicated Browser…**, choose a name and enter an optional starting hostname. DeskVM creates a separate Linux VM and a Mac shortcut. Drag it to your Dock and use the ordinary website. Sign-ins and downloads stay on that guest disk. The Mac administers the VM and the website still determines the account’s permissions.

Choose **Details → Use Secret…** for a dedicated browser with a start site or a personal terminal. To start from a login, choose **Settings → Secrets → In my browser or terminal** and pick or create a workspace. Try the built-in example with `example.org` before connecting a password manager. [Personal vault guide](docs/PERSONAL-VAULTS.md)

Use [personal workspaces](docs/PERSONAL-WORKSPACES.md) to create a browser or terminal, save a versioned setup and let each colleague sign in independently. For limited access to a specific monitoring record, try the optional [self-hosted check service](integrations/access/README.md) with synthetic data. Run `deskvm skill show` for the bundled agent instructions.

See the [workspace roadmap](docs/WORKSPACE-ROADMAP.md) for design decisions, current limits and pilot criteria.

## Give an agent a VM

Choose **VMs → Install Terminal Command**. Try one command from your Mac.

```sh
deskvm sandbox run -- uname -sm
# Linux aarch64
```

This starts a disposable Debian guest. It runs offline, has no Mac directory mounted, and discards its disk when the command finishes. For the shared agent workflow pictured above, use a release that lists agent workspaces or build this checkout. [Build instructions](docs/GUIDE.md#build)

For repeated offline tasks, try `deskvm sandbox run --light -- uname -sm`. The first run prepares a clean disk. Later runs start a fresh one-CPU, 1 GiB VM from it. For project work, [Light with Firefox on demand](docs/GUIDE.md#light-workspaces) starts the browser only when you or the agent first view the page.

For work that spans several turns, ask for a retained workspace. Use the built-in demo, approve a copy of your commit, or pair a reusable project. For example, an agent can change a checkout page, open it in Firefox, and ask you which receipt to use. In **Workspaces → Open or Review**, select its chat, take control, make the choice, and return it with a note. The agent can continue with the same files and browser window. You can also [keep the VM for yourself](docs/GUIDE.md#leave-time-for-a-person-to-finish) and review its patch before deletion. Forks start independent guests from an approved disk baseline. [Retained workspace setup](docs/GUIDE.md#retained-workspaces-over-mcp)

For a feature spanning two repositories, ask “Create a DeskVM workspace to change the API and dashboard. Let me choose the folders. Run local tests and show me the patch.” The built-in copy starts offline. On a standard paired workspace, [configure a tool once](docs/TOOL-ACCESS.md). The agent runs an ordinary command. Preauthorize exact reads or decide each one in Run details. Choose a gateway for pinned inputs or a local vault for [Brokered GETs](docs/BROKERED.md) to a trusted service. [Explicit reads](docs/DEVELOPMENT.md) remain available. For trusted projects, [configure Direct](docs/DIRECT.md#two-projects-and-two-independent-decisions) to give the installer a temporary file and ask separately before a diagnostic uses a development API. Their commands and installation scripts can copy the credential. With [Local vault](docs/LOCAL-VAULT.md), the person chooses aliases for one run in DeskVM Vault. Use sample data to try it. A separate operator gateway and a loopback proxy are optional for this Direct setup.

Working with multiple agents? [Save a project template](docs/WORKSPACE-TEMPLATES.md) to give a reviewer read-only files and a builder a writable copy of the same version. Each gets its own VM and permissions.

## Install the agent skill

For Claude Code or Codex, [install the DeskVM plugin](plugins/deskvm/README.md) to get the shared skill and handoff notices. Claude Code also shows outstanding reviews above the prompt and adds `/deskvm-status`.

For Codex and Claude Code, [Set up agents](docs/AGENT-START.md) installs the native tools and skill together. Run `deskvm skill` for standalone instructions or to support another host.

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

DeskVM is a native Rust app built on Apple’s Virtualization.framework. General-purpose VMs can share a clipboard, folders and network with the Mac according to their settings. Dedicated personal apps disable Mac folder sharing, clipboard sync and automatic port forwarding. Agent workspaces use a separate profile. The host pairs a project and sets resource, network and lifetime limits. The harness keeps its chat and model credentials on the host.

[Command reference](docs/GUIDE.md#command-line) · [Project copies and patch review](docs/GUIDE.md#give-a-harness-a-reviewed-project-copy) · [Roadmap](ROADMAP.md) · [MIT license](LICENSE)

The bundled networking helper includes a patched copy of gVisor TAP under Apache-2.0. [Third-party license](net/third_party/gvisor-tap-vsock/LICENSE)
