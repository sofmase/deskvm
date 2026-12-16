# Seamless guest apps (Parallels-Coherence-like)

Goal: a Linux app in the VM, a browser first, shows as its own Mac window. No guest desktop,
standard Mac window controls, sharp on Retina.

## Design decisions, 2026-12-08

- **Own bridge, both ends ours.** A small Wayland compositor in the guest (`guest/deskvm-apps`,
  Rust + Smithay, MIT) and a vsock client in deskvm on the Mac. No third-party Mac apps
  (Cocoa-Way, Wawona, waypipe-darwin are references only; see the handoff's links).
  Rejected: a kiosk-style single app on the VM display (cannot do two windows, Dock icons);
  waypipe + a full Wayland compositor on the Mac (the Mac side must implement all of Wayland,
  and waypipe versions must match on both ends).
- **Wayland apps** in the guest; X11 apps later through XWayland. Seamless apps run in their
  own compositor, beside (not inside) the KDE desktop session.
- **⌘ acts as Ctrl** (⌘C, ⌘V, ⌘T, ⌘L), Control acts as Meta, as in the deskvm desktop.
- **No GPU** under VZ: apps render in software into `wl_shm` buffers; the compositor sends only
  damaged rectangles.
- Test machine: MacBook Pro Mac16,8 (M4 Pro), macOS 27.2.1. Screen capture is blocked by org
  policy: UI checks are by eye (owner) and by deskvm's `dump` control command (agents).

## Architecture

```
 guest (Linux)                                   Mac (deskvm)
 ┌──────────────────────────────┐   vsock    ┌──────────────────────────────────┐
 │ firefox ──wayland──┐          │  port 7100 │ AppBridge: VZVirtioSocketListener │
 │ other app ─────────┤ deskvm-  │◀──────────▶│  one NSWindow per toplevel,       │
 │                    │ apps     │            │  layer contents from pixels,      │
 │  (wl_shm buffers)  │ (Smithay)│            │  input + resize back to the guest │
 └──────────────────────────────┘            └──────────────────────────────────┘
```

- The guest connects to the host (CID 2) on vsock port **7100** and reconnects if dropped.
- Popups and menus (`xdg_popup`) are composited into their parent window's image in stage 1
  (clipped to the parent); separate popup windows come in stage 2.
- Server-side decorations (`xdg-decoration`): apps draw no title bar; the Mac window frame is
  the only frame.

## KDE window integration, 2026-12-09

The separate compositor (`guest/deskvm-apps`, protocol v1) runs apps beside KDE, so
single-instance apps cross over (Firefox launched from KDE opened a window in the Apps-mode
Firefox). Apps mode now mirrors **KDE's own windows** instead, like Parallels Coherence:
`guest/deskvm-coherence` (protocol v2) runs in the KDE session, streams each KWin window
(zkde_screencast → PipeWire), injects input (KWin fake input), and syncs the clipboard. Switching
modes moves every window; one Firefox, one clipboard. KDE VMs only; the v1 compositor stays for
other desktops for now.

## Apps mode (no terminal)

- **Apps** menu in the menu bar, and the same menu behind a menu-bar icon: per running VM, the
  mode switch and "Open app" (programs from the guest's `.desktop` files).
- **⌃⌘C** or the VM window's "Apps" button: hide the desktop window, programs open as Mac
  windows. ⌃⌘C from an app window shows the desktop again.
- Programs already open inside the KDE desktop stay there; only programs opened from the Apps
  menu (or `deskvm app`) become Mac windows.

## Wire protocol v1

Every message: `u32 len` (bytes after this field), `u16 type`, `u16 reserved (0)`, payload.
Little-endian. `str` = `u32 byte length` + UTF-8. Sizes in **logical points** unless the field
says pixels; `scale` converts (pixels = points × scale).

Host → guest

| type | name | payload |
|---|---|---|
| 100 | HostHello | `u32 version=1`, `u32 scale` (2 on Retina) |
| 101 | Configure | `u32 id`, `i32 w`, `i32 h` (points; window content size) |
| 102 | CloseRequest | `u32 id` (the Mac close button; the app may ask to save) |
| 103 | Focus | `u32 id`, `u32 focused` (1/0) — keyboard focus follows the key Mac window |
| 104 | Key | `u32 id`, `u32 evdev keycode`, `u32 pressed` (1/0) |
| 105 | PointerMove | `u32 id`, `f64 x`, `f64 y` (points, from the window content's top-left) |
| 106 | Button | `u32 id`, `u32 evdev button` (BTN_LEFT 0x110, RIGHT 0x111, MIDDLE 0x112), `u32 pressed` |
| 107 | Scroll | `u32 id`, `f64 dx`, `f64 dy` (points; trackpad deltas, positive = content moves up/left) |
| 108 | Launch | `str command` (run through `sh -c` with this compositor's `WAYLAND_DISPLAY`) |
| 109 | PointerLeave | `u32 id` |

Guest → host

| type | name | payload |
|---|---|---|
| 1 | Hello | `u32 version=1` |
| 2 | WindowNew | `u32 id`, `i32 w`, `i32 h` (points), `str title`, `str app_id` |
| 3 | WindowTitle | `u32 id`, `str title` |
| 4 | Frame | `u32 id`, `u32 buf_w`, `u32 buf_h` (pixels), `u32 n`, then `n` × (`u32 x, y, w, h` in pixels followed immediately by `w*h*4` bytes BGRA8 premultiplied, rows tight) |
| 5 | WindowClose | `u32 id` (the toplevel is gone) |
| 6 | SizeHints | `u32 id`, `i32 min_w, min_h, max_w, max_h` (points, 0 = none) |
| 7 | Cursor | `u32 shape` (0 default, 1 text, 2 pointer, 3 wait, 4 none, 5 resize-ew, 6 resize-ns) |

Rules:
- The first Frame after WindowNew or a size change covers the whole buffer.
- The host replies to every Frame implicitly by nothing; the guest paces by the app's
  `wl_surface.frame` callbacks, sent after the Frame is written to the socket (back-pressure).
- Key repeat is done by the guest (Wayland clients repeat themselves via `repeat_info`).

## Wire protocol v2 (deskvm-coherence)

v1 plus: HostHello and Hello `version=2`;
- Guest → host 2 WindowNew: `u32 id, i32 w, i32 h, str title, str app_id, u32 parent, i32 x, i32 y, u32 kind`
  (parent 0 = top level, else x/y are points from the parent's content top-left; kind 0 normal,
  1 dialog, 2 popup/menu/tooltip: borderless child window on the Mac that never takes focus).
- Guest → host 8 WindowMove: `u32 id, i32 x, i32 y` (child windows).
- Guest → host 9 Clipboard: `str text`. Host → guest 111 Clipboard: `str text` (both modes; the
  host sends its text after Hello, on ⌘ keys in app windows, on window focus and once a second).
- Guest → host 10 CursorImage: `u32 w, u32 h, i32 hot_x, i32 hot_y`, then `w*h*4` bytes BGRA8
  premultiplied (guest pixels; the host divides by the scale it sent in HostHello). Taken from
  the PipeWire SPA_META_Cursor of the window streams (pointer mode "metadata"), sent only when it
  changes; w = 0 hides the cursor. The host shows it while the pointer is over that VM's windows.
- Guest → host 11 WindowSize: `u32 id, i32 w, i32 h, u32 cfgs` (points). Sent when a window's
  content size settles (150 ms) away from the size the host has, or 400 ms after a Configure
  it did not follow; `cfgs` = Configures the guest had received for it. The host resizes its
  window (content top-left kept) unless it has sent a later Configure or the user is dragging.
- Guest → host 12 WindowMinimize: `u32 id`. The app minimized a mirrored top-level window (its
  own title-bar button): the host minimizes its window to the Dock and the guest restores the
  KDE window at once (no KDE desktop to bring it back from; a minimized window has no picture).
- Host → guest 110 SetMode: `u32 apps` (after the guest's Hello and on every switch; 0 = the
  guest closes all mirrored windows, the connection stays for the clipboard).
The host reads v1 WindowNew from a v1 guest.

## Wire protocol v3 (GPU windows)

v2 plus: HostHello and Hello `version=3`. A host that draws with the Mac GPU says 3; the guest
then offers KWin GPU buffers (DMA-BUF, linear) for each window stream before shared memory, and
sends GPU windows as references to the buffer instead of pixels:
- Guest → host 14 GpuFrame: `u32 id, u32 resource, i32 w, i32 h, i32 crop_x, i32 crop_y,
  i32 crop_w, i32 crop_h, u32 flags, u32 serial` (flags bit 0: opaque; `serial` numbers the
  window's buffers). `resource` is the buffer's virtio-gpu
  resource id (the host's virglrenderer resource), found with `DRM_IOCTL_VIRTGPU_RESOURCE_INFO`
  on the guest's render node. The guest waits for the buffer's GPU writes (poll on the
  DMA-BUF) before sending it, and keeps it from KWin until the host answers.
- Host → guest 113 GpuDone: `u32 id, u32 serial`. The host copied the buffer (on the GPU, into an
  IOSurface of its own); the guest hands it back to KWin and sends the newest buffer that came
  meanwhile. One buffer per window is out at a time; an answer whose serial is not the buffer
  out (the stream got new buffers meanwhile) is ignored. Only the VM with the GPU device gets its
  GpuFrames shown.
A window whose buffers are shared memory still sends Frame (4). A v2 host never gets GpuFrame.

The host copies a GpuFrame's crop into one of three IOSurfaces per window, skipping one the
window server still shows. For a window shown by a Mac app's own process (Mac app shortcuts),
DeskVM hands that process the IOSurface as a Mach port: DeskVM checks in a random bootstrap name,
passes it to the presenter it starts (`DESKVM_SURFACES`), the presenter says hello with a port
of its own, and DeskVM only sends to the process ids of presenters it started (from the audit
trailer). Without that rendezvous the pixels go over the presenter's socket as a Frame.


## Windows that draw their own title bar (v3 hosts and guests, optional)

Apps with client-side decorations (Firefox, Chrome, GTK apps) draw their own title bar inside
the window. The stream is the client area, so KDE's own title bar (server-side decorations) is
never in it: those windows keep the Mac title bar, and these hide it.
- WindowNew ends with `u32 flags` (after `kind`); bit 0 (own title bar): a normal window or
  dialog without KWin's decoration (its frame is its client area; KWin's `noBorder` stays
  false for apps that asked to draw their own decoration, and on Wayland it marks windows the
  user, a rule or a borderless maximize took the border from, which get no flag). The host hides its title bar: the content
  fills the window, the title and the three buttons go, clicks under it reach the guest. The
  window stays titled (rounded corners, shadow, edge resizing, Dock minimize, full screen).
  Older guests end before the flags; the host reads 0 and keeps its bar.
- Guest → host 15 WindowDecor: `u32 id, u32 flags`. The flags changed after WindowNew (KWin's
  `decorationChanged`); the host shows or hides its bar and keeps the content rect.
- Guest → host 16 WindowDrag: `u32 id` (top-level windows; the guest places child windows with
  WindowMove). KWin started an interactive move of the window (the app
  asked: its title bar was dragged; `interactiveMoveResizeStarted` with `move`). If the host's
  left button is down in that window, its next drag event starts a native window drag
  (`performWindowDragWithEvent:`: screens, Spaces, tiling) and the guest gets the button release,
  which ends KWin's move. Otherwise (the click already ended) it does nothing.
- Guest → host 17 WindowZoom: `u32 id`. A top-level window with its own title bar became
  maximized in KDE (its maximize button, a title-bar double-click): the host zooms its window.
  The Configure for the new size makes the guest's resize end the KDE maximize at that size,
  so the app's button toggles the Mac zoom. At most one a second per window (an app that
  maximizes again at once is zoomed on its next change); a window that opens maximized is
  zoomed right after its WindowNew.

Hosts that do not know these types ignore them; closing and minimizing need nothing new (the
app closes its window, WindowMinimize).

Limits: windows that draw no title bar at all also have no KWin frame (`mpv --no-border`,
frameless Qt windows); they lose the Mac bar and can only be moved from inside the app. Full
screen hides KWin's decoration for every window, and so does maximizing when KWin hides the
borders of maximized windows. KWin drops the decoration before it reports the new state, so
the flag is kept while a window is full screen or maximized, or its frame fills the screen (or
the maximize area, with borderless maximized windows). A window announced full screen, or
maximized with borderless maximized windows, gets no flag (and so a second bar) until it leaves
that state. KWin 5.27 scripts cannot tell a maximized window, so no zoom there.

## Trackpad scrolling (any version, optional fields)

Host → guest 107 Scroll may continue with `u32 phase, u32 momentum, u32 flags`: the Mac event's
NSEventPhase bits for the fingers and for the Mac's momentum glide (began 1, stationary 2,
changed 4, ended 8, cancelled 16, may begin 32), and flags bit 0 = precise deltas (trackpad or
Magic Mouse; the deltas are points, not wheel lines ×10). A gesture's events can carry no
motion (began, ended). Older guests read the first three fields and ignore the rest; older hosts
send none, which reads as 0.

deskvm-coherence sends a scroll with phases to a virtual two-finger touchpad
(`src/trackpad.rs`, uinput, named "DeskVM Mac trackpad") rather than KWin's fake input. Fake
input scrolls carry no axis source, so toolkits treat them as a mouse wheel: Chrome multiplies
each value by 12 and animates it, GTK makes wheel clicks of it. The touchpad gives apps
finger-source `wl_pointer` scrolling in pixels with `axis_stop`, the same as a Linux laptop:
- Fingers land on the first motion and move 1.6 mm in two frames: libinput decides "scroll"
  after 1.5 mm and starts posting from the frame after a touch first moves, so the first Mac
  delta already scrolls (measured with `libinput debug-events`: 47 of 47 points posted).
- libinput posts 10.516 units per millimetre on the adaptive profile at any speed. The helper
  sets that profile, no natural scrolling and no tapping over KWin's D-Bus, and moves the
  fingers by the point deltas ÷ 10.516.
- Apps scale touchpad pixels themselves, so the fingers move less for apps that multiply
  them (`trackpad::engine_gain`: the engine beside the executable of the window under the
  pointer, looked up inside the process's root, so Flatpak apps count). Chromium (Chrome, Edge,
  Electron apps; `icudtl.dat`) multiplies every Wayland axis value by 12 unless its
  `WaylandUnscaledTouchpadScrolling` feature is on (default off); Gecko (Firefox, Thunderbird;
  `libxul.so`) scrolls 4 pixels per pixel. Other apps, and every Xwayland window (X11 scroll
  steps, which the engines scale their own way), get gain 1; their speed was not measured. Measured in the owner's Debian VM (scale 2) before:
  Chrome 159 12.2 and Firefox ESR 153 4.0 CSS pixels per Mac point; after: a 577-point flick
  scrolls 576 pixels in both, and a 300-point swipe 300 in Firefox. KDE's Scrolling speed for
  the device (System Settings → Touchpad, default 1) applies on top.
- The Mac's momentum events keep the fingers moving, so a flick glides along the Mac's curve.
- The fingers lift 250 ms after the gesture or glide ends (a new scroll touch or motion first
  cancels the lift), so apps see a stop with no speed left and add no fling of their own. This matters
  when a touch to move the pointer cuts the Mac's momentum mid-glide: Chromium flings on from
  the last frames' speed unless the lift comes more than 200 ms after them. With 100 ms, a
  300-point swipe that ended at speed scrolled Chrome 969 px.
- While the fingers are down (a gesture and its glide) the guest pointer stays where the gesture
  began and windows are not restacked, unless a button is down (a drag). Chromium times the
  pause before a lift from its last pointer event of any kind (`last_pointer_frame_time_`), so
  a moving Mac mouse made every lift look fast and Chrome flung on 300 to 600 px after a glide
  was stopped. After the lift (and 50 ms more when a move or click waited, so the lift lands
  first: uinput and fake input take different paths into KWin) the helper moves the pointer to
  the Mac's latest position the usual way, restacking included. A click lifts the fingers at
  once and waits for that lift (Chromium stops a fling at the press).
  Only a move of 2 points or more counts: the Mac sends its position with every scroll event.
  When the fingers touch again after such a move and start to move (a mouse moves without
  stopping the glide), that is a new gesture where the pointer is now; two fingers that only
  rest keep the old gesture. The old one ends first: at once in the same Mac window (a fling
  the app starts then stops at the new gesture's first scroll: Chromium cancels it), and in
  another window once its last motion is 210 ms old (that app gets no scroll to cancel it).
  The new gesture starts once the pointer is placed, plays what queued meanwhile over four
  frames, and takes its gain from the Mac window under the Mac pointer. A first version
  counted every position report as a move and waited 210 ms before each such gesture: the
  owner felt back-to-back flicks stall and jump.
- Wheel events and scrolls with no phases keep fake input, and so does everything until KWin
  has the device and took those settings (the helper retries `/dev/uinput` for a minute after
  it starts, for udev to grant it).

Delivery: DeskVM installs the agent of its own build in Debian VMs (OPS-07: the release app
bundles a Debian 13 build, `tools/build-debian-agent.sh`, and `ensure_apps` installs it over SSH
when the VM's version marker differs; Quick Launch installs it before it starts the session, and
an agent already serving a base VM's session keeps running until that session ends). With it, `install.sh` (and the Debian template build)
installs a udev rule giving the active session's user `/dev/uinput` (`70-deskvm-uinput.rules`,
`uaccess` as for game controllers) and a libinput quirk that turns touch-jump detection off for this device
(`deskvm-trackpad.quirks`): libinput scales each frame's motion to a 12 ms interval, so the
frames written together as the fingers land, and fast flicks, would count as jumps. KWin reads
quirks when it starts, so in a VM that got the agent while running (a template VM's first
session too), until the next login, the first two events of each gesture and the fastest
flicks' frames are dropped. Without `/dev/uinput` the helper
logs it and keeps fake input.

## Wire protocol v4 (file drag)

v3 (with the title bar and trackpad messages above) plus: HostHello and Hello `version=4`. The guest's Hello adds `u32 caps` after the version:
bit 0 a file drop can be made, bit 1 a guest drag can be taken out. A v3 host ignores the extra
field; a v4 host reads 0 from an older guest and offers no file drag. Coordinates are a window's
content-local points, or for window id 0 fractions of the guest screen (the Desktop window).
- Host → guest 114 DropFiles: `u32 serial, u32 id, f64 x, f64 y, str uris`. The host has copied
  the files into a new `~/Downloads/DeskVM/<time>` folder; `uris` is their text/uri-list. The
  guest raises the window if needed and drops the list at the point (docs/INTEGRATION-POLICY.md).
- Guest → host 18 DropResult: `u32 serial, u32 status` (0 an app took the files, 1 nobody did and
  the folder was opened, 2 failed).
- Host → guest 115 DragProbe: `u32 serial, u32 id, f64 x, f64 y`. The pointer left the window with
  the left button held: take the guest drag under the pointer if it carries files.
- Guest → host 19 DragOut: `u32 serial, str uris`. The probe found a drag of files.
- Host → guest 116 DragOutEnd: `u32 serial`. The host's drag ended, or it declined: refuse the
  guest drag. The host then sends the button release.

Serials are random and never 0, because DeskVM and the Mac app processes of one VM share its
connection. A Mac app process sends DropFiles, DragProbe and DragOutEnd to DeskVM, which passes
them on only for that process's windows and probes, and only while the policy allows the direction;
DeskVM sends that process the guest's DragOut for its probe, and its own `0x7f10 HostCaps: u32 caps`
(the guest's Hello caps; never on the guest connection).

## Stages and tester checks

Stage 1 (now): one guest browser window as its own Mac window. Checks (by eye on the Mac):
1. `deskvm app fed firefox` shows Firefox as its own Mac window, no guest desktop.
2. Drag, resize, minimise, close with Mac controls; resize re-lays out the page.
3. Typing in the URL bar works; Hebrew/English switching behaviour recorded. Trackpad scroll.
4. Sharp text on Retina.
5. Close and relaunch: no leftover guest process, no orphan Mac window.
6. Scrolling and YouTube feel, deskvm CPU at idle, recorded.

Stage 2: clipboard (text, then images), two windows, popups as child windows.
Stage 3: files via virtio-fs, open-with from Finder, `xdg-open` from the guest.
Stage 4: Dock icons per app, launcher entries, notifications.
Stage 5: HiDPI polish, multi-monitor, IME, audio, cursor shapes, performance (compression,
IOSurface).

## Risks

Popups, subsurfaces, clipboard offers, cursor, IME, fractional scale are where per-app bridges
break. No 3D under VZ: video and WebGL are slow and cost battery. Frames are raw pixels in
stage 1 (a full Retina frame is 16 MB; damage keeps it small; compression later).
