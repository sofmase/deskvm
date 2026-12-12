# DeskVM delivery board

Source snapshot · 2026-12-12 · dev.38 build · [previous release](https://github.com/sofmase/deskvm/releases/tag/v0.1.1-dev.37). The tagged board records local evidence. Use the [publisher receipt](#release-verification) to check the released build.

## Requests

| ID | State | Owner | Outcome | Acceptance | Evidence or next step |
| --- | --- | --- | --- | --- | --- |
| PM-01 | Released | Core | Keep incoming requests visible | Each item has an owner, a check and a next step. Interrupted work stays visible. | dev.36 · tools/work_board.py validates IDs and status at build. AGENTS.md requires capture before switching. |
| UX-01 | Released | Mac | Simplify Workspaces | Generic empty state, compact populated list, quick creation, explicit access decisions. | dev.36 · Native AppKit snapshots and control trees in a private test copy. src/library/personal_hub.rs. Physical review tracked by UX-02. |
| UX-07 | Released | Mac | Make Workspaces a single product surface | One destination, creation flow and list for every workspace. Show activity, permissions and connections in context. Keep the setup and VM controls available. | dev.37 · ce53f75 · tools/test_agent_library.py and tools/test_library_navigation.py · single menu entry, neutral status filters, direct Activity and sidebar Connections. In an isolated AppKit copy, cancelling Agent project left no connection or run. |
| UX-05 | Released | Mac | Open personal and agent workspaces in one window | One Library view with status filters and stable navigation to an agent session. Opening the list never starts a guest or changes control. | dev.37 · ce53f75 · tools/test_library_navigation.py · empty list, two live runs, saved filter, pending review first, stale clicks ignored and control unchanged. |
| UX-06 | Released | QA | Verify navigation under real window constraints | Check controls at minimum and default size, return to the list, verify Quick Launch, settings, personalized names and scoped links. | dev.37 · ce53f75 · tools/test_agent_library.py and tools/test_library_navigation.py · Quick Launch, settings and scoped links. Isolated AppKit renders at 920×560 and 1120×720. Synthetic ⌘1 and ⌘2 worked and stayed disabled in a scoped view. Physical review stays under UX-02. |
| PM-02 | Released | Core | Keep the delivery board consistent after publication | A verified release receipt updates the snapshot without changing the tagged sources. A missing or mismatched receipt cannot promote an item. | dev.37 · ce53f75 · tools/test_work_board.py · a named release receipt updates checked IDs only. Missing, mismatched, duplicate and review items fail. Check the live receipt under REL-02. |
| UX-02 | Review | Mac | Finish the wider UI review | Review connections, activity, settings, profile and vault flows with a person on a Mac at two sizes using keyboard and pointer. | Automated layouts in UX-06. Observe a person switching, cancelling and returning to the same item. |
| UX-04 | Review | Mac | Complete the workspace navigation review | Review personal and agent entry points with a first-time user. Verify task switching never transfers authority. | UX-05 and UX-07 cover the common list and native checks. First-time user review remains open. |
| UX-03 | Released | Mac | Keep everyday shortcuts and advanced controls | Quick Launch, Dock apps and VM settings stay reachable. No renaming saved workspaces. | dev.36 · tools/test_agent_library.py checks menu and advanced VM options. Physical Dock interactions still need UX-02. |
| DIR-01 | Released | Core | Deliver directly to an environment variable or file | A normal command gets only its configured value at invocation. Refusal performs no read. Temporary credentials are removed. | dev.36 · tools/test_workspace_tools.py --direct · synthetic env, refusal, cancellation, literal filtering, cleanup and replay. |
| DIR-02 | Released | Core | Install dependencies normally | A real package manager uses the temporary configuration with no package inventory. | dev.36 · tools/test_workspace_tools.py --direct · real Linux Node and Yarn Classic via MCP with a synthetic TLS registry and temporary .npmrc. |
| DIR-03 | Released | Mac | Make Direct configurable by the owner | Choose a source, trigger, delivery and approval without hand-writing package routes. | dev.36 · tools/test_native_pairing.py · native Add Direct form, resource review, cancel with no grant. File delivery tested through a template. |
| DIR-04 | Checked | Core | Use the vault in a dedicated terminal | Keep standard input and add explicit one-command env or whole-file delivery. | tools/test-personal-vault.py · mocked subprocess, synthetic value and file permissions. Live terminal still needs VAULT-01. |
| NET-01 | Checked | Core | Design credential substitution | Define instance authentication, destination checks, TLS, revocation, refusal and test gates. | docs/BROKERED-DESIGN.md covers the requested design and release gates. NET-02 stays deferred. |
| NET-02 | Deferred | Core | Run a substitution proxy | A credential never enters the workload. Test cross-instance denial and expiry. | Requires review of NET-01 and a separate implementation decision. |
| DOC-01 | Released | Core | Align the interfaces | English docs, skill, plugin, mod and owner interface describe the same behavior. | dev.36 · tools/check_interfaces.py and tools/test_harness_plugins.py --hosts · 46 journeys and 10 plugin checks. |
| REL-02 | Released | Release | Publish dev.37 | Verify remote main, tag, app, plugin and both checksums. | dev.37 · ce53f75 · Four downloads verified by the publisher. |
| REL-01 | Released | Release | Publish the tested preview | Main, tag and packaged sources match. Four downloads verify. | dev.36 · cf99d49 · four downloads matched, DMG integrity, ZIP and skill verified. |
| VAULT-01 | Review | QA | Test real vault enrollment | Staging account owners verify both supported vaults, rotation and denial. | Synthetic fixtures only. Requires separate staging authorization. |
| HAND-01 | Review | QA | Validate the human handoff | A person accepts and returns control in a real chat, reviews and cancels a file export. | Automated handoff checks do not cover the physical interaction. |
| BASE-01 | Released | Core | Personal browser, terminal and vaults | Separate sign-in with a dedicated shortcut and explicit delivery. | dev.30 through dev.35 · docs/PERSONAL-VAULTS.md |
| BASE-02 | Released | Core | Agent workspaces and project copies | Review projects, discover a profile, run and reconnect. | dev.33 · 44fa5e7 · docs/WORKSPACE-PROFILES.md |
| BASE-03 | Released | Core | Reviewed resource reads | Preconfigured tools consume reviewed inputs on demand. | dev.35 · 2c3fe57 · docs/TOOL-ACCESS.md |
| SEC-01 | Review | Security | Establish the pilot boundary | Validate staging identity, incident response and independent approval before any production decision. | Use synthetic trials only. A separate device remains necessary where required. |
| DIR-05 | Checked | Mac | Configure Direct files and tools without JSON | Set an optional variable pointing at a temporary config and pin reviewed guest tools. Keep approvals separate and reject invalid names. | tools/test_native_pairing.py · file and env, path variable, digest validation, import control, final review and cancellation. tools/test_development_direct.py verifies actual imports via CLI. |
| REL-03 | Active | Release | Publish dev.38 | Verify remote main, tag, app, plugin and both checksums. | Build the reviewed commit and verify downloads. |
| OPS-01 | Checked | QA | Validate a full company development setup | Test multiple private repositories, lockfiles, registry and optional development APIs without unrelated credentials. | tools/test_development_direct.py · two Git roots, pinned Yarn lock, TLS with synthetic records, MCP edits, local tests, separate development API, denial, retry and cleanup. Live provider enrollment remains under VAULT-01. |
| OPS-02 | Planned | Core | Reduce operator setup for a local deployment | Evaluate a guest-resident issuer and first-run connection check with no manual operator deployment. | Current paired workflows need an authenticated gateway and loopback proxy. |
| ORG-01 | Deferred | Product | Distribute setups and govern use | Group catalog, personal sharing, expiry, revocation and audit have separate acceptance tests. | After local workflows. See docs/CLOUD-DESIGN.md. |
| ORG-02 | Deferred | Product | Separate diagnosis from changes | Read workspace for diagnosis, distinct write access with human approval at execution. | Requires enforcement outside an agent command and an independent decision. |

## Release verification

Run `python3 tools/work_board.py --html /tmp/deskvm-board.html` to render local evidence without a network request. Open the file and select **Open** to include active, planned, review and deferred work. A checked item has local evidence for its own acceptance criteria. Any outstanding reviews keep their own IDs.

After publication, use a checkout of the exact tag and run `python3 tools/work_board.py --published v0.1.1-dev.38 --html /tmp/deskvm-verified.html` with GitHub CLI access. The publisher first compares both downloads and checksums against the build, checks the app, archive, tag and main, then appends a single line to the release notes. The line consists of `DeskVM verified`, the full commit hash, the release work ID and the checked IDs shipped, separated by spaces.

This option checks the publisher's statement, matching tag, board and four uploaded files. It does not repeat the download checks. An absent receipt, a draft or an unverified ID fails the lookup. Unlisted work retains its recorded status. Keep the tagged commit immutable and carry the release evidence into the next source snapshot.

## Related work

[Product roadmap](docs/WORKSPACE-ROADMAP.md) · [Detailed backlog and handoff](AGENTS.md#backlog) · [Interface matrix](integrations/capabilities.json) · [Direct configuration](docs/DIRECT.md) · [Broker design](docs/BROKERED-DESIGN.md)

## Operating rule

Use Active for work underway, Planned for the queue, Review for missing evidence, Checked for locally verified scope, Released for a verified download and Deferred for an explicit later decision. A request stays on the board until it has evidence or a recorded reason to defer. A narrower check never closes a wider request. Use `python3 tools/work_board.py --html board.html` for a standalone, filterable snapshot. Rebuild after edits. This board is maintained by the people and agents working on the repository. It does not read chats automatically.
