---
name: deskvm
description: Create and open dedicated Linux apps on an Apple silicon Mac, prepare and review portable DeskVM templates, and request approved service checks through an enrolled workspace.
license: MIT
---

# DeskVM

## Dedicated personal apps

A dedicated browser belongs to the person. Open the named shortcut only when asked. Never take control of the browser, read its cookies or sign in on their behalf just because you helped create the setup. An app label like “GitLab Owner” does not change permissions at the site. The Mac administers the VM. Personal workspaces retain sign-ins on their own disk.

Use `deskvm personal help` to check support. If the build lacks these commands, say so and leave the requested workspace untouched. Use `deskvm list` and `deskvm personal status NAME` for an existing target. `deskvm personal open NAME` returns to that app. Never substitute another VM with a similar label.

- For **a separate browser**, choose a fresh VM name. With permission to create it, run `deskvm personal browser NAME "Work Browser" gitlab.example.org`. Use the hostname the user approved or omit the hostname for a blank page. Open it when requested. The person completes sign-in in the VM. The new shortcut can be dragged from Finder to the Dock.
- For **a reusable setup**, write `deskvm personal template browser "Work Browser" gitlab.example.org` or `deskvm personal template terminal "Work Terminal"` to a new JSON file. Place no secrets, login URLs, private files or scripts in a template. A reviewable description can still reveal a site or internal name.
- Run `deskvm personal review FILE`. Show the person the app, target, resources, image pin, sharing restrictions and any access binding. When approved, use `deskvm personal create NAME FILE REVIEWED_SHA256` with the digest from that exact review. A changed digest needs a new review. To share the original setup use `deskvm personal export NAME`. It emits JSON. Do not copy disks or VM bundles.
- For **access to a shared record**, use a separately enrolled check workspace, with the agent’s assigned identity. Draft it with `deskvm personal template check "Service check" SSH_ALIAS SHARE` if needed. Enrollment and remote approval belong to the customer. `deskvm personal access NAME request` returns an ID and a state. Report the ID and wait for an independent decision when pending. Check with `deskvm personal access NAME status ID`. Only an approved, requested check can run with `deskvm personal access NAME use ID`. Never issue owner commands, switch identities, extract the secret or treat access as permission to modify a service. On denial, expiry, a replaced binding or an uncertain outcome, stop. Inspect status before considering a new request.

## Other DeskVM environments

Use the exact personal VM or paired project the user names. A normal VM can share files, clipboard and networking. If a harness already has a retained project, use its assigned tools and lease for that project. A personal browser is separate. Drafting a setup never grants an agent control over a person's session.
