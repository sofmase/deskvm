# Start a task in DeskVM

Have a setup file? Use **Workspaces → New Workspace → Import setup…**. Start with the [example](WORKSPACE-MANIFEST.md) to try it without a real credential.

Open **Workspaces**. The first time, choose a task. When something is already there, select **Open** to continue or **New Workspace…** to start something else. **Quick Launch** stays at the bottom of the sidebar.

## I need a second browser

Choose **Browser**. Name it for the work you do there. Optionally enter a site such as `example.org`. First use prepares a [clean base](PREPARED-APPS.md). Each new browser boots its own copy. Sign in inside that window. Drag its Mac shortcut to your Dock for next time.

The browser keeps its own cookies and downloads on a separate VM disk. Your website determines the account's privileges. Closing a window can leave you signed in. Sign out at the site to end that session. [How personal workspaces work](PERSONAL-WORKSPACES.md)

For a faster next open, choose **Details → Prepare in background**. Wait for **Ready**. Stop the instance when you are done to release memory and turn off its network.

## I want a terminal I can come back to

Choose **Terminal** and name it. **Open** resumes the existing instance. **Details → New instance…** starts another from the same settings, on a clean disk. With several copies choose **Instances**. To share a configuration, choose **Details → Reuse & updates…**.

## I want my coding agent to try something

Choose **Settings → Agent connections → Install plugin…**. Select your chat app. Open **Try a prompt…** and start a new chat. Try “Start the DeskVM handoff demo and wait for me to take control.” The demo uses sample files. First use can require [image downloads](DEBIAN-IMAGES.md).

For a one-off development task, ask the agent to create a DeskVM workspace for the feature. Select the Git folders and review the commits before sharing. The agent works on copies. It may send files and results to its model provider. [Get started in chat](AGENT-START.md)

For repeat access choose **Agent** under New Workspace. Select folders and file access. Check **Set up secrets and network** if needed. Review the files and grant access. Choose **Use in chat…** and paste the request with your task. Each new plugin instance needs your confirmation. [Set up a workspace](WORKSPACES.md)

## I need a password or token

Open **Settings → Secrets**. Pick the destination.

- **In my browser or terminal** opens a login picker. Review the receiving app before sending anything. Try the [built-in example](PERSONAL-VAULTS.md) first.
- **In a new agent project** lets you choose files and a tool. Give the credential a name. With **Local vault**, choose the actual record when the task is running. [Direct](DIRECT.md) gives a command and its children the real value. [Brokered](LOCAL-VAULT.md) gives the tool a placeholder for supported reads. Check the destination and approval rule.
- **Existing tasks** lists eligible runs. Use **Refresh** if you just started one. Choose **Review task**, then **Connect vault…**. Connecting a vault and approving a command are separate decisions.

## Something is waiting for me

Choose **Workspaces → Needs attention → Review**. Check the task and what it is asking for. Opening the request leaves control unchanged. For a browser question, **Take control** opens the same local preview. **Return to agent…** resumes the session. Never enter credentials on a page supplied by the agent. **Settings → Activity** keeps recent and past runs. To end a project's future access, use **Settings → Agent connections → Revoke…**.

## I want the virtual machine controls

Choose **Advanced → Virtual machines** or press **⌘2**. **⌘1** returns to Workspaces. [Mac guide](GUIDE.md)
