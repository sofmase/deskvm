# DeskVM delivery board

Source snapshot · 2026-12-12 · [dev.36 release and verification](https://github.com/sofmase/deskvm/releases/tag/v0.1.1-dev.36) · [prior release](https://github.com/sofmase/deskvm/releases/tag/v0.1.1-dev.35). Checked means local evidence only. The release record is updated after download verification.

## Requests

| ID | State | Owner | Outcome | Acceptance | Evidence or next step |
| --- | --- | --- | --- | --- | --- |
| PM-01 | Checked | Core | Keep incoming requests visible | Each item has an owner, a check and a next step. Interrupted work stays visible. | tools/work_board.py validates IDs and status at build. AGENTS.md requires capture before switching. |
| UX-01 | Checked | Mac | Simplify Workspaces | Generic empty state, compact populated list, quick creation, explicit access decisions. | Native AppKit snapshots and control trees in a private test copy. src/library/personal_hub.rs. Physical review tracked by UX-02. |
| UX-02 | Planned | Mac | Finish the wider UI review | Review connections, activity, settings, profile and vault flows on a Mac at two sizes with keyboard and pointer. | Record each remaining flow separately. |
| UX-04 | Planned | Mac | Complete the workspace navigation review | Review personal and agent entry points with a first-time user. Verify task switching never transfers authority. | The new home links to Agent Workspaces. Agent sessions still use a separate view. |
| UX-03 | Checked | Mac | Keep everyday shortcuts and advanced controls | Quick Launch, Dock apps and VM settings stay reachable. No renaming saved workspaces. | tools/test_agent_library.py checks menu and advanced VM options. Physical Dock interactions still need UX-02. |
| DIR-01 | Checked | Core | Deliver directly to an environment variable or file | A normal command gets only its configured value at invocation. Refusal performs no read. Temporary credentials are removed. | tools/test_workspace_tools.py --direct · synthetic env, refusal, cancellation, literal filtering, cleanup and replay. |
| DIR-02 | Checked | Core | Install dependencies normally | A real package manager uses the temporary configuration with no package inventory. | tools/test_workspace_tools.py --direct · real Linux Node and Yarn Classic via MCP with a synthetic TLS registry and temporary .npmrc. |
| DIR-03 | Checked | Mac | Make Direct configurable by the owner | Choose a source, trigger, delivery and approval without hand-writing package routes. | tools/test_native_pairing.py · native Add Direct form, resource review, cancel with no grant. File delivery tested through a template. |
| DIR-04 | Checked | Core | Use the vault in a dedicated terminal | Keep standard input and add explicit one-command env or whole-file delivery. | tools/test-personal-vault.py · mocked subprocess, synthetic value and file permissions. Live terminal still needs VAULT-01. |
| NET-01 | Checked | Core | Design credential substitution | Define instance authentication, destination checks, TLS, revocation, refusal and test gates. | docs/BROKERED-DESIGN.md covers the requested design and release gates. NET-02 stays deferred. |
| NET-02 | Deferred | Core | Run a substitution proxy | A credential never enters the workload. Test cross-instance denial and expiry. | Requires review of NET-01 and a separate implementation decision. |
| DOC-01 | Checked | Core | Align the interfaces | English docs, skill, plugin, mod and owner interface describe the same behavior. | tools/check_interfaces.py and tools/test_harness_plugins.py --hosts · 46 journeys and 10 plugin checks. |
| REL-01 | Active | Release | Publish the tested preview | Main, tag and packaged sources match. Four downloads verify. | See the dev.36 release record for the post-publication download check. This source snapshot precedes upload. |
| VAULT-01 | Review | QA | Test real vault enrollment | Staging account owners verify both supported vaults, rotation and denial. | Synthetic fixtures only. Requires separate staging authorization. |
| HAND-01 | Review | QA | Validate the human handoff | A person accepts and returns control in a real chat, reviews and cancels a file export. | Automated handoff checks do not cover the physical interaction. |
| BASE-01 | Released | Core | Personal browser, terminal and vaults | Separate sign-in with a dedicated shortcut and explicit delivery. | dev.30 through dev.35 · docs/PERSONAL-VAULTS.md |
| BASE-02 | Released | Core | Agent workspaces and project copies | Review projects, discover a profile, run and reconnect. | dev.33 · 44fa5e7 · docs/WORKSPACE-PROFILES.md |
| BASE-03 | Released | Core | Reviewed resource reads | Preconfigured tools consume reviewed inputs on demand. | dev.35 · 2c3fe57 · docs/TOOL-ACCESS.md |
| SEC-01 | Review | Security | Establish the pilot boundary | Validate staging identity, incident response and independent approval before any production decision. | Use synthetic trials only. A separate device remains necessary where required. |
| OPS-01 | Planned | QA | Validate a full company development setup | Test multiple private repositories, lockfiles, registry and optional development APIs without unrelated credentials. | Current fixtures exercise one private dependency, copied Git roots and simulated sources separately. |
| OPS-02 | Planned | Core | Reduce operator setup for a local deployment | Evaluate a guest-resident issuer and first-run connection check with no manual operator deployment. | Current paired workflows need an authenticated gateway and loopback proxy. |
| ORG-01 | Deferred | Product | Distribute setups and govern use | Group catalog, personal sharing, expiry, revocation and audit have separate acceptance tests. | After local workflows. See docs/CLOUD-DESIGN.md. |
| ORG-02 | Deferred | Product | Separate diagnosis from changes | Read workspace for diagnosis, distinct write access with human approval at execution. | Requires enforcement outside an agent command and an independent decision. |

## Related work

[Product roadmap](docs/WORKSPACE-ROADMAP.md) · [Detailed backlog and handoff](AGENTS.md#backlog) · [Interface matrix](integrations/capabilities.json) · [Direct configuration](docs/DIRECT.md) · [Broker design](docs/BROKERED-DESIGN.md)

## Operating rule

Use Active for work underway, Planned for the queue, Review for missing evidence, Checked for locally verified scope, Released for a verified download and Deferred for an explicit later decision. A request stays on the board until it has evidence or a recorded reason to defer. A narrower check never closes a wider request. Use `python3 tools/work_board.py --html board.html` for a standalone, filterable snapshot. Rebuild after edits. This board is maintained by the people and agents working on the repository. It does not read chats automatically.
