# DeskVM workspace roadmap

**Workspace and instance.** Save the setup once. Run a clean instance, reopen an existing app, or let a chat request a reviewed project. [Local workflows](WORKSPACES.md) include owner confirmation for new plugin requests, in-window handback and local vault activation. The cloud boundary remains identity, central distribution, revocation and independent authorization.

**Browser handoff.** The agent can ask for a decision on a local page and wait for the owner to return control. For an external account, a pause alone cannot protect a password from software already running in the guest. HAND-02 tracks a separate trusted sign-in surface, scoped use of the session and tests for expiry and cancellation. Until then, use personal browsers for web sign-in.

**Share the setup. Decide access separately.** A person opens a dedicated app on a Mac. A coding agent works on reviewed copies of one or more repositories. An operator service can return a pinned dependency, one metric or a health result while keeping provider credentials on the service. These workflows are available without a DeskVM account. The organization-wide catalog and production actions remain proposals.

[Start with a task](FIRST-STEPS.md). For first use with restricted downloads, follow [Install the Debian images](DEBIAN-IMAGES.md). Start with the [profile guide](WORKSPACE-PROFILES.md) or [connect an agent](AGENT-START.md). A profile describes the job, a policy sets its limits and a workspace is the place where it runs.

**Current delivery**

**Workspace setup as code.** [Manifest and values](WORKSPACE-MANIFEST.md) use one local review path for app settings, public command variables, external vault references, egress and project limits. Distribution, organization-wide approvals and revocation across Macs remain separate work.

**Clean starts.** [Prepared app disks](PREPARED-APPS.md) separate the one-time setup from each new VM. Track time to create and time to a usable window independently.

**One workspace list.** Open a browser, a terminal or a project from Workspaces. The list combines dedicated apps and agent runs. It keeps personal sign-ins, project permissions and approvals separate. Choose **Settings → Activity** for run history or **Settings → Agent connections** to review access. See [the Mac guide](GUIDE.md).

See the [delivery board](../WORK.md) for scope and acceptance. The owner can [connect a local vault](LOCAL-VAULT.md) to one live run with a new choice or a confirmed saved selection. The local preview supports [Direct](DIRECT.md) for trusted commands and [mediated reads](TOOL-ACCESS.md) for fixed results. [Brokered reads](BROKERED.md) let the vault authenticate each HTTPS GET to one trusted service. The command receives a placeholder. [Share and compare setups](PORTABLE-SETUPS.md) locally. Owners can review per-run access history. Managed assignment remains deferred.

## The delivery order

| Step | User outcome | Open source scope | Next evidence |
|---|---|---|---|
| 1 · Personal apps | I recognize my admin window and know where my files go. | Dedicated browser, local disk, Dock shortcut, visible label and optional access to one personal login. | Compare with a browser profile on two Mac teams. |
| 2 · Reusable profiles | Ten colleagues start with the same setup and sign in separately. | Local catalog, guided revisions, multi-repository copies, paired discovery and pinned setups. | Roll out a revised definition and measure manual work. |
| 3 · Shared access | A colleague or an agent checks one service without receiving its monitoring key. | Self-hosted check with optional employee consent and owner review. Separate development reads with one local approval each. | Verify one staging vault and an independent approval device. |
| 4 · Organization | A platform lead can see who still uses an outdated setup. | Future optional management service. No cloud work in this release. | Validate a recurring problem and a paid pilot. |

The first three steps have local preview implementations. The remaining work below separates usability, integration and production assurance. These are product milestones, independent of the agent sandbox phases in the repository.

## 1 · Personal apps

**Try it.** Choose **Quick Launch → New Dedicated Browser…**. Name it **GitLab Owner**, leave the site empty for the walkthrough and choose **Create & Open**. Pin the shortcut if useful. Open it twice, switch windows and locate a test download. The browser, files and sign-in state belong to the guest. See the [personal workspace guide](PERSONAL-WORKSPACES.md).

**Technical design.** Reuse Mac Apps, the Debian image and the existing per-machine launcher. Store a versioned personal definition with the VM. Exclude dedicated workspaces from implicit Quick Launch selection. Omit the SPICE clipboard and Mac folder devices, filter Apps clipboard traffic in both directions and leave automatic port forwarding off. Block the usual clone, full export and snapshot paths. A personal workspace remains persistent. Closing its window does not revoke a web session.

**Tradeoff.** A [browser profile](https://support.mozilla.org/en-US/kb/profile-management) already separates browsing state. The VM also separates execution, the guest filesystem and installed tools. The Mac still owns the disk, administration, display and input. Keep a required dedicated device. [GitLab roles](https://docs.gitlab.com/user/permissions/) follow the identity and inherited membership. A second window cannot downgrade a privileged account.

**Pilot gate.** Platform engineering and security should compare DeskVM with a browser profile and the existing approved workflow. Use two teams of five, alternate order and include cold setup, warm return, incorrect-window use and misplaced downloads. Stop on any unexplained boundary crossing. Seek three voluntary users per team on at least three separate days in week two. These are proposed criteria. No customer results are claimed.

### Personal vaults

Open [Vaults](PERSONAL-VAULTS.md) to choose a login first, or **Use Secret…** to start from the workspace. A separate VM runs the Bitwarden CLI or Keeper Commander SDK. Remembering a pairing keeps a reference in that VM. Each delivery needs a fresh local decision. A destination that receives login fields can retain them. Agent approvals remain a separate service workflow.

Before a pilot, check vendor authentication and lock behavior using a dedicated account, exact browser hostname matches, command input, cancellation, guest clipboard managers and rotation. Use the synthetic example first.

## 2 · Reusable profiles

**Try it.** Choose **Manage Workspaces… → Details → Reuse & updates… → Export Profile…**. Open the file with **Settings → Saved setups → Import Profile…**. Review the purpose, use and stop conditions before saving it to the local catalog. Each person gets a separate disk and machine identity. A person can write the definition or ask an agent to draft it. The reviewer controls creation. Use **New Revision…** and **Compare Update…** to replace a setup alongside the original.

**Technical design.** One parser validates the schema, app type, resources, starting hostname and optional check binding. A review digest covers the normalized definition. A separate SHA-256 pin identifies the starting QCOW2. Installing the browser can still fetch current packages. Settings can reveal infrastructure names. Keep them out of public repositories if sensitive.

**Update path.** Generate a new revision, review the changes and provision alongside the existing workspace. Verify the new environment before retiring the old one. The template never carries forward an authenticated session. Test a second machine, repeated labels, a changed digest, a missing image and recovery after an interrupted launch. Add signed distribution and versioned tool packages only after testing who will maintain them.

**Pilot gate.** Have a second team import a setup without editing code. Record time to first usable window, support requests, stale versions and exceptions. If a shared file and existing endpoint tools solve the rollout problem, keep that workflow.

**Develop a feature.** Ask an agent to update the API and dashboard. Review both committed folders once. Run local tests offline. For a paired job, configure a [Direct binding](DIRECT.md) once. Run the reviewed installation command normally. Fetch a development metric only when diagnostics require it. Review the patch before releasing the VM. The [two-project check](DIRECT.md#two-projects-and-two-independent-decisions) exercises this with synthetic records and a locked dependency. [Development guide](DEVELOPMENT.md)

## 3 · Shared access

**Development resources.** An operator can offer a pinned file or numeric reading through an authenticated gateway. For an [exact tool command](TOOL-ACCESS.md), a Mac owner can preauthorize the listed reads or decide on first use. Direct file requests require approval. Keep this path separate from the self-hosted health-check approval queue. Neither path delegates a general vault session. Verify a real staging gateway, record scoping, expiry, denial, logging and revocation before a pilot. Tool setup and sign-in belong to the environment. Test a complete install across different backends with the same resource names. Production actions are outside this flow.

**Try it.** Choose **More options… → Check a service** on the new workspace page and draft an access policy in **Details**. A vault owner can grant the person direct access to a health check and require a separate decision for their enrolled agent. The operator publishes the reviewed policy. Requesters use **Requests…** and the owner uses **Details → Approvals… → Record Owner** in an independent terminal. For a delegated check, the policy can require **My Agent** consent first. The owner must still approve. The [offline demo and setup guide](../integrations/access/README.md) covers onboarding, history and revocation.

**Technical design.** Bind the share, target, exact record, revision, template digest, named owner, principal and lifetime on a customer-controlled service. An SSH forced command identifies the caller. A durable single-use claim precedes dispatch. The service checks expiry, revocation and the record value again. It performs one fixed read and returns a bounded result. Policy replacement invalidates outstanding requests. A crash can leave an uncertain outcome. Inspect the service before trying a fresh request.

**Limits.** A digest identifies a definition. It does not attest to the running machine. The operator assigns delegation. Per-use approval covers this service only. The local audit journal cannot reconstruct activity in an unrestricted CLI or browser. Keeper and Bitwarden adapters require independent staging verification. Keep write actions in approved pipelines.

**Pilot gate.** Security should verify distinct requester and approver devices, credential enrollment, service egress, rotation, audit reconciliation, clock behavior and recovery. Test simultaneous use, denial, expiry and revocation. Require zero unauthorized outcomes or secret values in exported evidence. Use an independent review before real credentials or production access.

## 4 · Optional management

See the [proposed architecture and delivery gates](CLOUD-DESIGN.md). A profile can be assigned directly or discovered through a group. Activation, delegation and permission to execute one action are separate decisions. The customer retains the execution authority and vault connections.

**Adoption test.** Pilot with two teams of five on managed test Macs. Start with synthetic data. A proposed threshold is six voluntary repeat users in week two. Aim for the second team to reuse the workflow in half its normal setup time without adding connector code. Compare support and integration hours with the existing solution. Stop on an unexpected transfer or unauthorized use.

A platform lead responsible for 100 browsers needs to distribute updates, identify outdated versions and resolve exceptions. Measure staff hours, missed updates and time to remove access. Seek a paid pilot for that work before building a hosted service. Keep authorization, record use and secrets under customer control.

Potential extensions include group assignment through an identity provider such as Okta, signed update distribution, remote approval routing, network policy checks and filtered audit forwarding to systems such as Microsoft Sentinel. Each requires its own compatibility test. No vendor integration is implied by this list.

## Use cases by decision

| Who | First useful workspace | Boundary or next decision |
|---|---|---|
| GitLab or GitHub administrator | Dedicated browser for a named admin identity | Identity and device policy remain external. |
| DevOps engineer | Linux terminal for approved CLI tools | Prefer short-lived read roles. The cloud provider sets their scope. |
| Engineer serving several clients | One VM per client from a common definition | Independently verify routing and sign-in for each client. |
| Developer reviewing dependencies | A disposable project with limited files and no unrelated credentials | Keep untrusted builds outside administration workspaces. |
| Developer working with an agent | Reviewed repository copies and an ordinary install using configured dependencies | Use Brokered for compatible services, Direct for trusted commands or a gateway for pinned reads. Review the patch before releasing the guest. |
| Owner of a vault record | One shared service check with a named approver | People can use direct or conditional access. Delegated checks require owner approval and can also require consent. |
| On-call engineer | A scoped read during an incident | Routine changes stay in CI/CD. Emergency execution needs a separately reviewed path. |
| Platform administrator | A versioned fleet of workspaces | Validate the cost of distribution, offboarding and audit before cloud investment. |

## Lightweight agent workspaces

Start in a fresh chat after installing the native plugin. A [paired project](WORKSPACE-TEMPLATES.md) can describe its purpose and limits before any VM starts. Keep a coding agent on an approved project copy, review the result and discard the workspace. A reviewed Direct tool can use a temporary file for a normal install. Check registry and client compatibility before a pilot. Release automation stays in CI/CD.

Choose [Light](GUIDE.md#light-workspaces) for an offline command or a project with an optional local preview. The harness keeps the conversation on the Mac. An agent can work in the VM, ask for a decision and let a person open Firefox there for the first time. Returning control keeps the live page. A fresh fork starts from the reviewed files with its own identity.

Measure time to the first command separately from time to a successful browser click. The current browser path still needs the Debian desktop image. The next comparison should trim its dependencies and measure cold download, memory and compatibility before changing the default.

## Release checks

Run [the development checks](INTERFACES.md) for changed commits, alias limits, denied reads, one-use approvals and temporary file staging. The fixture uses a simulated authenticated identity. Test a customer gateway separately.

Follow the [interface checklist](INTERFACES.md) and run `python3 tools/check_interfaces.py`. Check both host installations with `python3 tools/test_harness_plugins.py --hosts --binary target/release/deskvm.app/Contents/MacOS/deskvm`. A passed automated run still leaves human handoff, live provider authentication and organization controls to verify independently.

Run `python3 tools/test-personal-vault.py` with Python cryptography 40 or later, `cargo test --release --locked`, `go test ./...` in `net`, and `python3 -m unittest discover -s integrations/access`. Build with `./build.sh`. Run `python3 tools/test-personal-workspaces.py target/release/deskvm.app/Contents/MacOS/deskvm` and supply `--image PATH` for the stopped-VM checks. Use a fresh isolated root and free ports for every live trial. Verify a visible browser window, clipboard settings, absence of the Mac folder device, reuse of the correct shortcut and a complete synthetic approval cycle. Never use company credentials for a demo.
