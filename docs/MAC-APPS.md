# Linux apps on the Mac

For a fresh admin browser with separate sign-in state, start with [a dedicated workspace](PERSONAL-WORKSPACES.md). **Export Workspace Profile…** shares the reviewed setup. A shortcut to an existing VM reopens the same disk and can reuse a login.

Open the DeskVM menu bar item or **Quick Launch** in the library. Under a personal VM, choose **Mac Apps**. Pick a program, edit its Mac name if you want, and choose **Add & Show**. Finder selects the app in **~/Applications/DeskVM Apps**. Drag that app to the Dock to pin it. Spotlight can find the app after macOS indexes it. DeskVM leaves your Dock preferences alone.

The same menu shows a checkmark for saved apps. Choose a checked item to rename it. Reopen the app to see the new name on a running Dock icon. If you renamed a pinned app and macOS still shows the old shortcut, drag the renamed app to the Dock again. To remove a shortcut, move the generated app to the Trash. Linux stays installed.

Each open app in Apps mode has its own Dock and Command-Tab entry, even without a saved shortcut. **Firefox — Work** and **Firefox — Personal** have different identities. Windows and attached dialogs are grouped within each app. Open its icon again to return to the last window. If the VM is stopped or suspended, DeskVM starts or resumes it in the background. A locked Linux session still needs to be unlocked.

| Shortcut | Action |
| --- | --- |
| ⌘Tab | Switch apps |
| ⌘` | Switch windows of the current app |
| ⌘W | Ask the guest to close this window |
| ⌘Q | Ask the guest to close this app’s top-level windows. The program can prompt to save or cancel. |
| ⌘H | Hide this app’s windows |
| ⌘M | Minimize this window |
| ⌘N | Send Ctrl+N to a program that supports it |
| ⌃⌘F | Toggle full screen |
| ⌃⌘C | Return to the VM desktop |

**Suspend 10 Minutes After Last Window Closes** is off by default. Enabling it for one VM also pauses downloads, servers and other work in that VM when the timer expires. Starting with no windows never starts the timer. Opening an app, switching to the desktop or disconnecting the compositor cancels it.

## Scope

- Quick Launch **Terminal** keeps opening an SSH shell in Mac Terminal. The **Terminal** shortcut under Debian **Mac Apps** runs the guest’s graphical foot terminal.
- Installed applications come from visible graphical desktop entries. Programs without an entry can still have windows. Missing app IDs, shared IDs and launchers that start a differently named program can affect grouping. The legacy compositor has no dialog-parent metadata.
- Guest icons are rasterized inside Linux and cached with a DeskVM badge. When a guest has no readable icon or is offline, DeskVM uses its own icon and retries on the next launch. Custom guest environments need Python 3 and GdkPixbuf for icon extraction.
- An unavailable presenter falls back to the existing DeskVM window path. After a presenter crash the host asks the guest to enumerate open windows again. Their Mac positions can reset.
- The persistent shortcut points to its original machine identifier. A deleted VM is never silently replaced with a new VM of the same name. Keep DeskVM installed. If moving the host app outside Applications, open it once and save the shortcut again.
- Personal launchers do not participate in agent workspace access, approvals or handoff.

## Implementation and acceptance

The signed launcher doubles as a window presenter. DeskVM owns the VZ connection, clipboard and launch requests. It routes each window stream to the assigned process over private socket pairs and only accepts input events for windows owned by that process. The renderer uses the same AppView, IOSurface and input code as the fallback. No extra guest service is required.

Use an isolated DESKVM_ROOT when testing. The generated Applications folder then stays inside that root. The control socket supports `mac-apps NAME`, `mac-save NAME DESKTOP_ID [LABEL]`, `mac-idle NAME on|off` and `mac-action NAME DESKTOP_ID show|n|w|h|m|q`. The latter checks local AppKit menu equivalents with a key window. Test system switching separately on an unlocked Mac.

Check a cold and a suspended launch, duplicate clicks, a custom label, a non-Quick Launch app, two VMs with the same program, resize, a canceled guest save prompt, desktop round-trip, unexpected presenter exit and the idle timer. Verify the generated app with codesign and the Spotlight importer. Check the menu and saved icon again after upgrading DeskVM.
