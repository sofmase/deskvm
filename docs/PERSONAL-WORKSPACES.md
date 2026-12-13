# Personal workspaces

Open **Details → Edit setup…** to change the [workspace manifest](WORKSPACE-MANIFEST.md) for future instances. Browser, Terminal and Quick Launch’s dedicated browser use this editor.

If release downloads require sign-in, [install the verified Debian image](DEBIAN-IMAGES.md) before first use.

Give a browser or terminal its own Linux VM, Dock identity and local disk. Keep using the ordinary website or CLI. DeskVM does not require an account, a GitLab token or an agent.

## Open an admin browser

1. In **Quick Launch**, choose **New Dedicated Browser…**.
2. Choose a name. Enter the approved hostname without a scheme or path, or leave it blank to start on a blank page. Choose **Create & Open**.
3. DeskVM prepares a [clean browser base](PREPARED-APPS.md) once with the desktop image and bundled Firefox packages. Each new browser boots its own copy. Drag the shortcut Finder reveals to the Dock if you want to keep it there.
4. Sign in inside the VM. Use Command-Tab to switch to your everyday browser. Reopening the shortcut brings an existing window forward when possible.

**Skip Open** lets setup finish without opening the browser. The VM survives closing the window. Use the website’s sign-out controls to end its session. The shortcut always refers to the original machine. The starting hostname is a convenience. It does not restrict navigation.

For a first walkthrough, use a blank page and synthetic data. A company can require a separate administrative device. Keep that device and the approved access path in place. [GitLab roles](https://docs.gitlab.com/user/permissions/) follow the account and its memberships. If the account already has Owner access, signing in on another browser gives it the same access to that group. Keep that account signed out of the daily browser if the goal is to separate sessions. A genuinely lower role needs an identity arrangement supported by the organization.

## Manage personal workspaces

Open **Workspaces** in the Library or **Quick Launch → Manage Workspaces…**. With DeskVM running, `deskvm personal manage` opens the same view. **Running** includes running apps and ready runs. **Needs attention** shows waiting runs. **Open** launches a dedicated app. For an agent task, **Open** or **Review** shows the run without changing control. For an ordinary VM, choose **Virtual machines**.

`deskvm personal list` still lists only personal workspaces as JSON, including the VM name, revision, template digest and image status. The Library combines owner views locally. A connected agent cannot enumerate personal workspaces through MCP.

- Start with a browser, terminal or coding agent. **More options…** includes service checks and profile import. Choose **New Workspace…** to add another. Use **Save workspace** to keep a setup before creating a VM. **Settings → App profiles** contains [older recipes](WORKSPACE-PROFILES.md).
- **Details** shows the workspace and its access options. Use **Mac Shortcut…** to find or repair the shortcut. Under **Reuse & updates…**, choose **Edit setup…** to export the full manifest or **Export Profile…** for the app settings alone. A saved definition contains no disk or sign-in.
- A check uses a guest SSH alias and share name. The operator enrolls keys separately. **Requests…** shows requests. **Details → Approvals…** on an independent review terminal offers **My Agent** for employee consent and **Record Owner** for owner decisions. See [service enrollment](../integrations/access/README.md).

## Use one login

**Details → Use Secret…** starts from a browser with a configured HTTPS site or a dedicated terminal. **Settings → Secrets → In my browser or terminal** starts from the record. Select **Try Example** for a synthetic login. The [personal vault guide](PERSONAL-VAULTS.md) covers both paths, the separate vault VM and delivery limits. Your template contains no vault connection or record binding.

## Reuse a setup

Choose **Mac Apps → Export Workspace Profile…** under the VM in Quick Launch. Select a new file. Use **Quick Launch → Open Profile File…** to review it and create another machine. The recipient gets an independent disk, SSH key and machine identity. Each person signs in separately. Duplicate labels get a local suffix.

The profile file (also called a template by the original CLI) holds optional guidance, a label, app, starting hostname or optional service binding, revision, resource sizes and the Debian image digest. Site names and internal aliases can be sensitive. Review them before sharing. The template represents the original setup. Later installed software, file changes and sign-ins stay on that machine.

### Command line

Install the CLI from the VMs menu. Replace the sample hostname with your approved site, or omit it. The VM name is a short identifier. The label is the display name.

```
deskvm personal browser owner "Work Browser" portal.example.org
deskvm personal open owner
deskvm personal status owner
deskvm personal export owner > owner.json
deskvm personal review owner.json
deskvm personal create second-owner owner.json REVIEWED_SHA256
deskvm personal shortcut second-owner
```

A person or agent can also draft a file without creating a VM.

```
deskvm personal template browser "Admin Browser" > browser.json
deskvm personal template terminal "Operations" > terminal.json
deskvm personal review terminal.json
```

Review the settings and use the exact review digest as the last argument to `create`. This detects a changed definition between review and creation. It does not authenticate the author. A terminal template opens the Linux terminal in Apps mode. Install any additional tools inside the guest through your normal approved process.

### Updates

In **Details**, choose **New Revision…** to edit the app name, start site and starting resources. **Compare Update…** reads an updated template from a colleague. Review the differences and choose **Save Revision…** or **Create Alongside**. A revision must increase and keep the app type and service binding. Use a new workspace for a different service. Re-enroll a revised check under its new digest. A user who receives a new template still needs independent authorization.

For the same workflow in the terminal, start with a new file, review the proposed revision and choose a fresh VM name.

```
deskvm personal revise owner > owner-v2.json
deskvm personal compare owner owner-v2.json
deskvm personal create owner-v2 owner-v2.json REVIEWED_SHA256
```

Keep templates in version control. Move work over only after verifying the new VM. Retire old sessions at the provider. Existing disks remain readable when the bundled image changes. A mismatched image pin blocks new creation. The image digest pins the starting QCOW2. Firefox and guest package updates have their own lifecycle, so this does not provide a reproducible package lock.

### Boundaries

| Surface | Personal app behavior |
|---|---|
| State | Persistent local VM. The Mac hosts its disk and may store suspension state or backups. Sign-ins can survive restarts. |
| Sharing | No SPICE clipboard device, Apps clipboard sync or Mac home-folder device. Read-only guest settings and system integration may still be present. |
| Networking | Ordinary outbound networking and host administration remain available. Automatic application port forwarding is off. The personal preset does not join a private overlay by default. |
| Access | No automatic pairing with an agent. The Mac still controls the VM through the application, input, display and host administrative tools including SSH. |
| Copies | The normal snapshot, restore, clone and full VM export operations are disabled for this preset. Template export does not copy disk contents. |
| Assurance | Use on a trusted Mac. This separation cannot protect a session from a compromised host, stop all data transfer or provide a log of every browser action. |

Use [self-hosted checks](../integrations/access/README.md) to share one named capability. Keep a personal login separate from that flow. The [workspace roadmap](WORKSPACE-ROADMAP.md) covers the distinction.

### Agent instructions

`deskvm skill show` prints the bundled instructions. `deskvm skill install --dir PATH` creates `PATH/deskvm/SKILL.md` without replacing an existing customized file. Point it at the skills directory your harness uses. The skill can draft a setup for review. It does not grant the agent access to personal sessions.
