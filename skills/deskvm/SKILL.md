---
name: deskvm
description: Run Linux commands, hand a DeskVM agent workspace to a person and resume it, open dedicated personal apps, review portable templates, or request approved service checks on an Apple silicon Mac.
license: MIT
---

# DeskVM

Use DeskVM on the Apple silicon Mac running the harness or its configured VM tools. Honor an explicitly named VM or workspace first. If this chat already has a retained workspace, reconnect with its saved session and run. If that target is unavailable, report the problem before choosing another VM. For a new task, choose based on what must survive the next tool call.

- **One command.** Use the configured `run_in_vm` tool, or run `deskvm sandbox run --json -- uname -sm` from the Mac. The default disposable guest is offline. Its disk goes away when the command finishes.
- **A project, browser, or human decision.** Acquire a retained workspace on the paired connection before starting. Use the approved project baseline. Save the session and run from `acquire_workspace`. Poll `workspace_status` through startup. When the phase is `ready` and the owner is `agent`, save the current version. Use that lease for file, command, and browser tools. Reuse the same operation ID and arguments when recovering a lost response.
- **A dedicated personal app or an enrolled check.** Use the dedicated personal commands below. Do not connect over SSH or assume agent control.
- **An ordinary personal VM.** If the person requested their own general-purpose VM, use `deskvm list` to identify it. Check `deskvm status NAME` before working there. Use `deskvm ssh NAME uname -sm` to verify the guest. Ask which VM they mean if the name is ambiguous.

If a person needs time to review the result, set `run_seconds` shorter than `ttl_seconds` when supported. Give them the returned deletion time. Use `help_seconds` only when a missed answer should stop the whole run. If status is `retained`, the decision is `kept`, `help_expired` or `run_expired`, or Deep Agents raises `RunStopped`, tell the person why the run ended. Stop using that workspace. Never retry for a lease, launch a substitute or release the person's copy.

For long commands, if the harness offers `workspace_command_output`, call `execute_in_workspace` with `stream=true`. Save the lease and operation. Read both output channels, then save `next_cursor` for the next page. Continue through `done=true` and check the exit status. Reconnect with the same lease after an interruption. Stop reading when ownership changes.

For a handoff, ask one concrete question using `ask_workspace_human`. Show the returned `activity_url` in the originating chat. Yield control. For MCP, check the matching `workspace_decision`, its fresh lease, and the decision kind and note. A declined request ends that action even if the agent has regained control. In Deep Agents, use the `ask_human` tool and let the host await the decision with `workspace.await_decision(request_id)`. Re-observe the window before sending input. Use `report_workspace_task` for progress or a review request when that tool is available. Use a short summary suitable for the Mac owner.

The harness owns the conversation and credentials. Check its available tools. Installing the skill does not configure an MCP server or pair a project. If the installed DeskVM has only personal VM commands, identify the missing workspace capability before proceeding. A personal VM can have shared files, clipboard and networking.

When the owner needs a result, keep the run available for review and export. Release a run created for this task after the requested result is secured and its lifetime is over. Keep a pre-existing or user-selected run available unless the owner asked to end it. An unknown command outcome requires inspection before retrying.

## Dedicated personal apps

A dedicated browser belongs to the person. Open the named shortcut only when asked. Never take control of the browser, read its cookies or sign in on their behalf just because you helped create the setup. An app label like “GitLab Owner” does not change permissions at the site. The Mac administers the VM. Personal workspaces retain sign-ins on their own disk.

Use `deskvm personal help` to check support. If the build lacks these commands, say so and leave the requested workspace untouched. Use `deskvm personal list` and `deskvm personal status NAME` for an existing target. `deskvm personal open NAME` returns to that app. Never substitute another VM with a similar label. To show the person the management window, use `deskvm personal manage` while DeskVM is running.

- For **updates**, save `deskvm personal revise NAME` to a new file, compare it with `deskvm personal compare NAME FILE` and report changed settings. Wait for approval of the specific revision and digest. Create alongside the original under a fresh name. An updated check needs new service enrollment. Leave previous sign-ins, disks and keys alone.
- For **request history**, only use the agent’s own enrolled check. `deskvm personal access NAME history [OFFSET]` returns up to six current-version requests. Follow the original request ID. Never substitute another approved row. If contact is lost after use, check status and stop on an uncertain result. Owner approval, policy publication and revocation stay with the human or service operator.

- For **a separate browser**, choose a fresh VM name. With permission to create it, run `deskvm personal browser NAME "Work Browser" gitlab.example.org`. Use the hostname the user approved or omit the hostname for a blank page. Open it when requested. The person completes sign-in in the VM. The new shortcut can be dragged from Finder to the Dock.
- For **a reusable setup**, write `deskvm personal template browser "Work Browser" gitlab.example.org` or `deskvm personal template terminal "Work Terminal"` to a new JSON file. Place no secrets, login URLs, private files or scripts in a template. A reviewable description can still reveal a site or internal name.
- Run `deskvm personal review FILE`. Show the person the app, target, resources, image pin, sharing restrictions and any access binding. When approved, use `deskvm personal create NAME FILE REVIEWED_SHA256` with the digest from that exact review. A changed digest needs a new review. To share the original setup use `deskvm personal export NAME`. It emits JSON. Do not copy disks or VM bundles.
- For **access to a shared record**, use a separately enrolled check workspace, with the agent’s assigned identity. Draft it with `deskvm personal template check "Service check" SSH_ALIAS SHARE` if needed. Enrollment and remote approval belong to the customer. `deskvm personal access NAME request` returns an ID and a state. Report the ID and wait for an independent decision when pending. Check with `deskvm personal access NAME status ID`. Only an approved, requested check can run with `deskvm personal access NAME use ID`. Never issue owner commands, switch identities, extract the secret or treat access as permission to modify a service. On denial, expiry, a replaced binding or an uncertain outcome, stop. Inspect status before considering a new request.
