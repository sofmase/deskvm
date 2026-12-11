---
name: deskvm
description: Run Linux commands in a local DeskVM on an Apple silicon Mac, work in an explicitly selected personal VM, or hand a retained agent workspace to a person and continue in the same run.
license: MIT
---

# DeskVM

Use DeskVM on the Apple silicon Mac running the harness or its configured VM tools. Honor an explicitly named VM or workspace first. If this chat already has a retained workspace, reconnect with its saved session and run. If that target is unavailable, report the problem before choosing another VM. For a new task, choose based on what must survive the next tool call.

- **One command.** Use the configured `run_in_vm` tool, or run `deskvm sandbox run --json -- uname -sm` from the Mac. The default disposable guest is offline. Its disk goes away when the command finishes.
- **A project, browser, or human decision.** Acquire a retained workspace on the paired connection before starting. Use the approved project baseline. Save the session, run, and control version returned by `acquire_workspace`. Poll `workspace_status` until ready. Use that lease for file, command, and browser tools. Reuse the same operation ID and arguments when recovering a lost response.
- **A personal VM.** If the person requested their own VM, use `deskvm list` to identify it. Check `deskvm status NAME` before working there. Use `deskvm ssh NAME uname -sm` to verify the guest. Ask which VM they mean if the name is ambiguous.

For long commands, if the harness offers `workspace_command_output`, call `execute_in_workspace` with `stream=true`. Save the lease and operation. Read both output channels, then save `next_cursor` for the next page. Continue through `done=true` and check the exit status. Reconnect with the same lease after an interruption. Stop reading when ownership changes.

For a handoff, ask one concrete question using `ask_workspace_human`. Show the returned `activity_url` in the originating chat. Yield control. For MCP, check the matching `workspace_decision`, its fresh lease, and the decision kind and note. A declined request ends that action even if the agent has regained control. In Deep Agents, use the `ask_human` tool and let the host await the decision with `workspace.await_decision(request_id)`. Re-observe the window before sending input. Use `report_workspace_task` for progress or a review request when that tool is available. Use a short summary suitable for the Mac owner.

The harness owns the conversation and credentials. Check its available tools. Installing the skill does not configure an MCP server or pair a project. If the installed DeskVM has only personal VM commands, identify the missing workspace capability before proceeding. A personal VM can have shared files, clipboard and networking.

When the owner needs a result, keep the run available for review and export. Release a run created for this task after the requested result is secured and its lifetime is over. Keep a pre-existing or user-selected run available unless the owner asked to end it. An unknown command outcome requires inspection before retrying.
