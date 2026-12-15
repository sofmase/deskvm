# GPU acceleration for Linux guests: research spike

Status: research only (2026-12-09). Nothing was built, installed or run for this document.
Sources are listed at the end; versions and dates were checked on 2026-12-09.

## Summary

**The problem.** A deskvm VM has no graphics card that can do real work. Apple's
Virtualization.framework (VZ) gives a Linux guest a screen it can draw on, but no way to send
drawing work to the Mac's GPU. So everything in the guest is drawn by the CPU: KWin (the KDE
window manager) and Firefox use `llvmpipe`, a software stand-in for a GPU. Scrolling Firefox
keeps 1.3 to 3 CPU cores busy in KWin alone.

**What is possible now (December 2026).**

1. **VZ still has no built-in GPU for Linux guests**, in macOS 26 or 27. Apple's GPU support in
   VMs (paravirtualized Metal) is for macOS guests only.
2. **But macOS 27 added "custom Virtio devices"** (`VZCustomVirtioDevice`, WWDC26). An app can
   now add its own virtual device to a VZ VM, including shared memory between guest and Mac.
   That is enough to build our own virtual GPU **inside VZ**, keeping everything else deskvm
   uses (suspend, Rosetta, shared folders, vsock, networking, sound). Three small open-source
   projects did this between September and December 2026: one runs a full GPU-accelerated
   Linux desktop (Hyprland) this way, one runs Vulkan in the guest. The owner's Mac runs macOS
   27.2.1, so this is available today.
3. **libkrun** (a VM library from Red Hat built on Apple's lower-level Hypervisor.framework)
   already has a GPU device for Vulkan, but using it means replacing VZ as deskvm's engine:
   deskvm would lose suspend-to-disk, Rosetta, sound and the display that follows the window,
   and would gain a Vulkan-only GPU that nobody has shown running a KDE desktop on a Mac.
4. **QEMU** (with patches) runs a GPU-accelerated KDE Plasma desktop on a Mac today, but it is a
   separate GPL program with 35 out-of-tree patches, no suspend with the GPU on, and it would
   replace VZ too.

**Recommendation.** Build our own virtual GPU as a VZ custom device (option 2). Start with
OpenGL forwarding (VirGL), the path proven for desktops; add Vulkan (Venus) on the same device
later. Keep today's 2D display as the fallback for macOS before 27 and for suspend.

**What it would cost.**
- About 2,000 to 4,000 lines of new Rust in deskvm (a virtio-gpu device, a binding to
  `virglrenderer`, a Metal-backed window view), plus bundling three or four C libraries
  (virglrenderer, ANGLE or a Vulkan driver) inside `deskvm.app`. An estimate, not measured.
- Requires macOS 27 on the Mac and a recent guest (Linux 7.2+, Mesa 26.2.4+ for Vulkan; plain
  OpenGL forwarding works with older guests).
- Suspend (save to disk) cannot keep GPU state. A VM with the GPU on would either shut its GPU
  users down before suspend or not offer suspend. Nobody has solved this; every project in this
  space (RiftVM, QEMU, libkrun) has the same gap.
- The display following the window may need extra work: one project found it could not get
  config-space writes from the guest and fixed the resolution at boot.

**Smallest next step (not done):** a one-day probe that adds an empty virtio-gpu custom device
to a throwaway VZ VM from Rust and checks that the Fedora guest's `virtio_gpu` driver binds to
it with blob memory. Details in [Recommendation](#recommendation).

## Words used in this document

| Word | What it is, and its job here |
|---|---|
| **GPU** | The Mac's graphics processor. Draws pixels far faster and cheaper than the CPU. |
| **VZ** | Apple's `Virtualization.framework`: a complete virtual machine (devices, display, suspend). deskvm uses it today. |
| **HVF** | Apple's `Hypervisor.framework`: only the CPU and memory part of a VM. Everything else (disks, screen, network) the app must write itself. libkrun and QEMU use it. |
| **virtio** | The standard way a VM's devices talk to the guest: shared rings of requests (virtqueues). Linux has drivers built in. |
| **virtio-gpu** | The virtio graphics device. In "2D" mode it only carries finished pictures. In "3D" mode it also carries drawing commands for the host GPU. |
| **scanout** | One virtual monitor of a virtio-gpu device: the picture the guest wants shown. |
| **Mesa** | The Linux graphics library that turns an app's OpenGL/Vulkan calls into work for a GPU driver. |
| **llvmpipe** | Mesa's software "GPU": runs OpenGL on the CPU. What deskvm guests use today. |
| **OpenGL / Vulkan / Metal** | Graphics programming interfaces. Linux apps use OpenGL or Vulkan; the Mac GPU only speaks Metal. Something must translate. |
| **VirGL** | A way to forward **OpenGL** from the guest to the host. Guest side: Mesa's `virgl` driver. Host side: `virglrenderer`, which replays the commands on the host's OpenGL. |
| **Venus** | The same idea for **Vulkan**. Guest side: Mesa's `venus` driver. Host side: `virglrenderer` replays the commands on a host Vulkan driver. |
| **virglrenderer** | The host-side C library that does the replaying for both VirGL and Venus. MIT licence. |
| **ANGLE** | Google's library that implements OpenGL ES on top of Metal. Gives virglrenderer an OpenGL to replay on, on a Mac. |
| **MoltenVK / KosmicKrisp** | Libraries that implement Vulkan on top of Metal. MoltenVK is the old one (deprecated by Khronos in October 2026); KosmicKrisp (LunarG, part of Mesa) is the new, fully conformant one. |
| **Zink** | Mesa's OpenGL implemented on top of Vulkan. With Venus, it gives the guest OpenGL without VirGL. |
| **blob / host-visible memory** | GPU memory owned by the Mac and mapped straight into the guest's address space, so data is not copied. Venus needs it. |
| **16K pages** | macOS on Apple silicon maps memory in 16 KiB pages; Linux guests use 4 KiB pages. Host memory mapped into the guest must be 16 KiB aligned. This broke Venus on Macs until autumn 2026 (see below). |

## Where deskvm is today

- `src/main.rs` `build_configuration` (line ~856) adds a `VZVirtioGraphicsDeviceConfiguration`
  with one scanout; `VmWindow` shows it in a `VZVirtualMachineView` (line ~1438) with
  `setAutomaticallyReconfiguresDisplay(false)`; `fit_display` (line ~1550) resizes the guest
  display to the window; the guest's `deskvm-display` script follows with `kscreen-doctor`.
- Keyboard and mouse are VZ USB devices, fed by `VZVirtualMachineView`.
- KWin compositing and animations are turned off in the guest because of llvmpipe
  (`AnimationDurationFactor=0` in `src/main.rs`, lines ~507, ~652, ~976).
- Apps mode (`src/apps.rs`, `guest/deskvm-coherence`) already ships only changed pixels per
  window over vsock, and injects input through KWin's fake-input protocol.
- deskvm depends on these VZ features: `saveMachineState`/`restoreMachineState` (suspend),
  virtiofs shares including the Rosetta share, `VZVirtioSocketDevice` (Apps mode, port 7100),
  a file-handle network attachment to deskvm-net/gvproxy, virtio-snd, the EFI boot loader with
  a variable store, a SPICE agent port that must stay for saved states to resume.

## Option 1: Virtualization.framework as it is

**How it works.** `VZVirtioGraphicsDeviceConfiguration` (macOS 13+) is a virtio-gpu in 2D mode:
"Linux renders the content, gives the rendered frame to Virtualization framework, which can then
display it" (WWDC22, session 10002, "Virtio GPU 2D"). Its only settings are scanouts. The GPU
device with Metal (`VZMacGraphicsDeviceConfiguration`, macOS 12+) is for macOS guests only.

**What changed since.** macOS 26: no Linux graphics changes found. macOS 27 (WWDC26 session 224,
"Expand the capabilities of your Virtualization app"): macOS guest provisioning, USB
passthrough (AccessoryAccess), vmnet topologies, DiskImageKit, and **custom Virtio devices**
(option 2). The session's Linux graphics content is nil; its "Metal features like argument
buffers and indirect command buffers" item is for macOS guests. Reports of GPU/Neural Engine use
in macOS 27.3 betas concern macOS guests and private APIs.

**Verdict.** No accelerated path for Linux guests in VZ's own devices. No Venus, no VirGL, no
paravirtual Metal for Linux.

## Option 2: our own virtio-gpu inside VZ (macOS 27 custom Virtio device)

**The idea.** Keep VZ for everything. Add one device of our own: a virtio-gpu that speaks the
3D protocol. The guest's normal `virtio_gpu` kernel driver and normal Mesa drive it; deskvm
receives the drawing commands and hands them to `virglrenderer`, which runs them on the Mac's
GPU. deskvm shows the result in its own window.

```
guest (Linux)                                   Mac (deskvm, one process)
KWin / Firefox                                  VZ (CPU, disk, net, sound, vsock, virtiofs, suspend)
  │ OpenGL           Vulkan                      deskvm gpu module (VZCustomVirtioDevice, ID 16)
  ▼                   ▼                            │ virtqueue commands
Mesa virgl driver   Mesa venus driver              ▼
  └──── virtio_gpu kernel driver ── virtio ──▶  virglrenderer ──▶ ANGLE (GL→Metal) / KosmicKrisp (Vulkan→Metal)
                                                   │ finished frame (a Metal texture)
                                                   ▼
                                                deskvm window (CAMetalLayer), no copy through the CPU
```

**The Apple API (macOS 27.0, checked in Apple's documentation JSON).**
- `VZCustomVirtioDeviceConfiguration`: `deviceID` (16 = GPU), `pciClassID`, `pciSubclassID`,
  `virtioQueueCount`, `mandatoryFeatures`, `optionalFeatures`, `deviceSpecificConfiguration`
  (the virtio-gpu config struct as bytes), `sharedMemoryRegions`
  (`VZVirtioSharedMemoryRegionConfiguration(regionID:size:)`), `supportsSaveRestore`,
  `provider`. Added through `VZVirtualMachineConfiguration.customVirtioDevices`.
- `VZCustomVirtioDevice` at run time: `queue(at:)`, `negotiatedFeatures`,
  `guestMemoryMapping(atPhysicalAddress:length:)` (read guest RAM for DMA),
  `sharedMemoryRegions` → `VZVirtioSharedMemoryRegion.mapMemory(_:atOffset:size:)` /
  `unmapMemory(...)` (map Mac memory into the guest: what Venus blobs need), `update(_:)` (new
  device config, same size), `requestReset()`.
- `VZCustomVirtioDeviceDelegate`: `didReceiveNotificationFor` (a queue has work),
  `DidAcceptDriverOk`, `WillPause/WillResume/WillReset/WillStop`, `SaveState`/`ShouldRestore`.
- `VZVirtioQueueElement`: read and write the descriptor chain, `returnToQueue()`.
- The objc2 crate deskvm uses (`objc2-virtualization` 0.3.2, October 2025) predates macOS 27,
  so these classes need hand-written `extern_class!` declarations.

**Maturity: young, but shown to work.**
- **RiftVM** (github.com/riftvm/riftvm, MIT, Swift, first commit 2026-09-07, v0.5.6 article
  2026-09-21): exposes device ID 16 through `VZCustomVirtioDevice`; the stock guest
  `virtio_gpu` driver binds; **VirGL** with virglrenderer on **ANGLE's Metal backend**; Hyprland
  desktop; scanout presented "zero-copy" into the window's Metal layer; VZ's own graphics
  device removed. glmark2 (1280×720, GLES2) vs llvmpipe: terrain 45×, refraction 19×, phong
  2.6×, simple model 0.97×; a 60-second redraw held 60 fps. Limits it reports: no GPU state in
  save/restore; input goes over vsock + uinput in the guest because "custom devices get no
  callbacks on guest config writes" (so no custom virtio-input); guest resolution fixed at boot.
- **vzgpu** (github.com/Quiet-Wolfe/vzgpu, MIT, Objective-C, 2026-10-15): **Venus** on a custom
  device, in-process virglrenderer, host Vulkan via KosmicKrisp or MoltenVK. Fedora 45 Beta
  guest (kernel 7.2.0), macOS 27.2, M5: guest `vulkaninfo` shows `Virtio-GPU Venus (Apple M5)`,
  Mesa 26.2.4; a compute test passed. 8 GiB shared region (ID 1) with 16 KiB-aligned
  `mapMemory`. Found two fence bugs in the krunkit fork of virglrenderer (crash on context
  destroy, fences signalled early) and patched them. Display was per-app Wayland windows
  (sommelier + a Mac compositor), not a desktop, and it tore.
- **metal-virtio** (github.com/defilantech/metal-virtio, Apache-2.0, 2026-12-05): a custom
  virtio-gpu carrying Metal compute work (llama.cpp, MLX). Compute only, not graphics.
- Nobody has published KWin/Plasma on this path yet.

**Guest requirements.**
- VirGL (OpenGL): the `virgl` driver is in every distro's Mesa; no new kernel needed. This is
  what makes it the safer first step.
- Venus (Vulkan): needs host-visible blobs aligned to 16 KiB. Linux 7.2 added
  `VIRTIO_GPU_F_BLOB_ALIGNMENT` (commit 7b5121c3374e, Sergio Lopez, merged 2026-05-20); Mesa
  MR !44783 "venus: honor the virtio-gpu blob alignment" (merged 2026-09-28) is in Mesa 26.3.0
  (tagged 2026-11-09) and was backported to 26.2.4. Fedora 44 today ships Mesa 26.2.8 and
  kernel 7.3.8, so stock Fedora 44 should work without patches; Fedora rawhide has Mesa 26.3.1.
  Fedora 43 (deskvm's current Fedora) could not be checked from here: check
  `rpm -q mesa-vulkan-drivers kernel` in the guest. Ubuntu 24.04 (kernel 6.8, Mesa 25.x) needs
  a newer kernel and Mesa, or the patched Mesa from the `slp/mesa-libkrun-vulkan` COPR.
- Rosetta keeps working: it needs a 4 KiB-page guest kernel, which is also what we have (vzgpu
  checked that a 16 KiB-page kernel breaks Rosetta).
- KWin 6.7 on VirGL has a known freeze (KWin wraps shared-memory client buffers as udmabufs and
  virglrenderer rejects them): workaround `KWIN_DISABLE_UDMABUF_IMPORT=1` (Benehiko/vee #182,
  2026-09-06, seen on a Linux host with QEMU).

**What deskvm would change.**
- `src/main.rs` `build_configuration`: when GPU is on and macOS ≥ 27, add the custom device
  (ID 16, features `VIRGL | EDID | RESOURCE_BLOB | CONTEXT_INIT | BLOB_ALIGNMENT`, config
  struct, one shared region) and drop `VZVirtioGraphicsDeviceConfiguration`. Note the gotcha:
  removing or adding a device breaks resuming an existing saved state, so switching a VM's GPU
  mode needs a cold boot.
- New `src/gpu/` module: `device.rs` (delegates, virtqueue loop on the device's dispatch
  queue, the virtio-gpu control and cursor protocol: display info, EDID, resources, scanouts,
  contexts, fences, blob map/unmap via `VZVirtioSharedMemoryRegion`), `virgl.rs` (FFI to
  `virglrenderer`), `present.rs` (scanout → `CAMetalLayer`, cursor plane).
- `VmWindow` in `src/main.rs`: in GPU mode, our own `NSView` instead of `VZVirtualMachineView`;
  `fit_display` raises a display-change event on our device (`update(_:)` the config's
  `events_read`, then config interrupt) instead of `reconfigureWithSizeInPixels`.
- Input: `VZVirtualMachineView` feeds VZ's USB keyboard and mouse; without it, deskvm needs
  another route. Reuse Apps mode's: `src/apps.rs` already maps Mac keys to evdev
  (`evdev_key`) and `deskvm-coherence` injects through KWin fake input. Whether
  `VZVirtualMachineView` can still forward input with no VZ graphics device is untested.
- Suspend (`VmWindow::suspend`, line ~1705): GPU state cannot be saved. Simplest: in GPU mode,
  offer "Shut down" instead of "Suspend", or let suspend fail cleanly
  (`supportsSaveRestore = false`; what `saveMachineState` then does is untested).
- `build.rs` / `build.sh`: build or fetch `virglrenderer`, ANGLE (for VirGL) and later
  KosmicKrisp + the Vulkan loader (for Venus); copy into `deskvm.app/Contents/Frameworks`,
  sign with the app.
- Guest (`src/firstboot.rs`, cloud-init in `src/main.rs`): turn KWin compositing and
  animations back on in GPU mode; set `KWIN_DISABLE_UDMABUF_IMPORT=1`; for Venus, check kernel
  and Mesa versions.
- A per-VM setting `gpu=off|on` (default off until proven), shown on the Hardware tab.

**Risks.**
- The API is one release old; RiftVM reports no config-write callbacks (affects display
  resize and rules out a custom virtio-input).
- virglrenderer on macOS lives in forks (slp's `0.10.4e-krunkit` for Venus; RiftVM's and others
  for ANGLE); upstream virglrenderer 1.3.0 was reported incompatible with krunkit on Apple
  silicon. deskvm would carry a fork and its bugs (vzgpu found two).
- A guest can crash the host side: virglrenderer runs inside deskvm's process. A bug there
  takes down deskvm and every running VM, unlike today. Mitigation later: run the renderer in
  a helper process (virglrenderer has a "render server" mode).
- Suspend loses GPU state (see above).
- macOS 27 only; older Macs keep the 2D path.

## Option 3: libkrun as deskvm's VM engine

**How it works.** libkrun (github.com/containers/libkrun, Apache-2.0, Rust with a C API) is a
whole VMM as a library on Hypervisor.framework. Its EFI variant boots ordinary disk images.
Its virtio-gpu is built on crosvm's `rutabaga_gfx` with `virglrenderer`; on macOS it uses
Venus → MoltenVK → Metal. krunkit (its command-line front end, used by Podman machine and Lima)
turns the GPU on headless: `VIRGLRENDERER_VENUS | VIRGLRENDERER_NO_VIRGL`, no display
(krunkit `src/context.rs`). Its `--device virtio-gpu` and `virtio-input` options are accepted
for vfkit compatibility and ignored.

**Versions.** Stable: libkrun 1.19.8 (2026-11-06, also on crates.io as `libkrun`), krunkit
1.3.2 (2026-07-03). `main` is libkrun 2.0, "not backwards compatible", "still under active
development". 1.19.8 includes PR #886 (`VIRTIO_GPU_F_BLOB_ALIGNMENT`, merged 2026-10-01), so
with a Linux 7.2+ guest and Mesa 26.2.4+ Venus works without guest patches; older guests need
slp's patched Mesa from COPR. Homebrew tap `slp/krun` builds it with
`virglrenderer-krun` 0.10.4e (slp's fork, `-Dvenus=true`) and MoltenVK.

**From Rust.** Link `libkrun.dylib` through its C API (`include/libkrun.h`,
`libkrun_display.h`, `libkrun_input.h`), or the 2.0 Rust bindings
(`bindings/libkrun-via-libc`). 1.19.8 calls: `krun_create_ctx`, `krun_set_vm_config`,
`krun_set_firmware`, `krun_add_disk2`, `krun_add_net_unixgram` (deskvm-net works: same
socket type, optional vfkit magic), `krun_add_virtiofs`, `krun_add_vsock_port2`,
`krun_set_gpu_options2`, `krun_add_display` + `krun_set_display_backend`,
`krun_add_input_device`, `krun_start_enter`.

**Hard facts from the source that shape the design.**
- `krun_start_enter` "only returns if an error happens… the VMM assumes it has full control of
  the process, and will call exit()". deskvm runs many VMs in one process, so each VM would
  become a helper process (like deskvm-net), with the display and input passed back to the
  deskvm window over IPC.
- Display: a C vtable (`configure_scanout`, `alloc_frame`, `present_frame`). On each flush
  libkrun reads the **whole scanout** back from the GPU into the frame on the CPU
  (`flush_resource` → `transfer_read`, `src/devices/src/virtio/gpu/virtio_gpu.rs`): about
  16 MB per frame at 2560×1600, so a CPU copy per frame. Displays are fixed at configuration
  (`krun_add_display(width, height)`); no resize call. The only display backend in the repo
  is a GTK example for Linux; on a Mac deskvm would write its own.
- Sound: 1.19.8's virtio-snd has only a PipeWire backend (Linux hosts). No sound on macOS.
- Suspend: none. 2.0 adds pause/resume in memory, not save to disk.
- GL: krunkit disables VirGL. A KDE desktop would need KWin on Zink over Venus over MoltenVK.
  No published KWin/Plasma run on that stack on a Mac was found. The PR #886 author states
  "GNOME, Firefox WebGL and glmark2 on Venus" on a Fedora 44 guest (kernel 7.2.7, Mesa main);
  krunkit has no display, so how GNOME was shown is not explained.

**What deskvm would lose / gain.**

| Feature deskvm uses | With libkrun |
|---|---|
| Suspend/resume (`saveMachineState`) | Lost (pause in memory only, 2.0) |
| Rosetta for Linux (`VZLinuxRosettaDirectoryShare`) | Lost (VZ only); FEX or box64 instead |
| virtiofs shares | Kept (libkrun's own passthrough) |
| vsock (Apps mode) | Kept, as guest port ↔ Mac Unix socket; `src/apps.rs` listener rewritten |
| Networking via deskvm-net / gvproxy | Kept (`krun_add_net_unixgram`) |
| Display + follows window | Own backend, CPU copy per frame, fixed size |
| Keyboard / mouse | Own virtio-input backend (`apps.rs` evdev map helps) |
| Sound | Lost |
| EFI boot of the existing disks | Kept (EFI variant + EDK2) |
| GPU | Gained: Vulkan (Venus). OpenGL only via Zink, unproven for KWin |

**What deskvm would change.** A new engine beside VZ: `src/engine/krun.rs` (helper process
per VM, config from `vm.conf`), `VmWindow` split into "VZ window" and "frames window",
`src/apps.rs` vsock via Unix sockets, `build.sh` bundles libkrun, virglrenderer, MoltenVK or
KosmicKrisp, and the EDK2 firmware. Large: most of `src/main.rs`'s VM lifecycle.

**Risks.** Loses three features the owner uses daily (suspend, Rosetta, sound). The GPU is
Vulkan-first, and the desktop path (KWin on Zink) is unproven. 2.0 API churn.

## Option 4: QEMU with virtio-gpu-gl (VirGL, Venus) on Hypervisor.framework

**How it works.** QEMU's `virtio-gpu-gl` device with virglrenderer; `venus=on` adds Vulkan
(QEMU 9.2+). On macOS the GL display needs patches: Homebrew's QEMU "cannot draw with the
GPU".

**Usable today?** Yes, with a patched build. kdevm (github.com/charles-hood/kdevm, MIT,
2026-10) runs **Debian 13 + KDE Plasma 6 on Wayland with KWin compositing** on
`try-omarchy`'s QEMU 11.1.1 with 35 patches (Cocoa display, "VirGL on native macOS OpenGL",
memory reclaim, audio): `Mac window (Cocoa, gl=on) ← virglrenderer ← virtio-gpu-gl-pci ←
Mesa virgl ← KWin Wayland`; idle about 7% of one core on an M4 Pro; Chrome reports hardware
compositing and WebGL on `virgl (Apple M4 Pro)`. This is the only public KDE-on-a-Mac-GPU
result found.

**Fit for deskvm.** Poor. QEMU is a program, not a library: deskvm would ship and drive a
QEMU binary per VM (GPL-2.0, source must be offered). It replaces VZ, so the same losses as
libkrun (Rosetta; suspend: `virtio-gpu-gl` sets a migration blocker, "virgl is not yet
migratable", `hw/display/virtio-gpu-gl.c` in QEMU 11.1.1). 35 out-of-tree patches to carry.
It is also very close to "use an outside VM app", which the owner rejected.

**Use for deskvm.** As evidence: KWin runs well on VirGL on a Mac, which supports starting
option 2 with VirGL.

## Option 5: other approaches

- **virtio-gpu "native context"** (QEMU 11, libkrun, used by muvm on Asahi Linux): the guest
  runs the real GPU driver's user-space part and the host passes commands to the host
  kernel's driver for the same GPU. Needs a Linux kernel GPU driver on the host. macOS has
  none, so it does not apply.
- **gfxstream** (Google's Android-emulator GPU protocol; libkrun `main` added it on
  2026-11-27): an alternative to Venus/VirGL that works on Mac hosts for Android. Little Linux
  desktop use; not a first choice.
- **Per-app Wayland forwarding** (cross-domain + sommelier, as vzgpu and WSLg do): each guest
  window becomes a Mac window, buffers shared with the Mac. Fits deskvm's Apps mode later, on
  top of option 2. vzgpu saw tearing; the guest kernel's blob alignment check also rejects
  small cross-domain blobs (kernel patch posted 2026-10-06).
- **Render in the guest, ship only changes** (Apps mode today): saves copying, not drawing.
  KWin still draws every window with llvmpipe (measured 195-290% CPU while scrolling).
- **Cheaper software drawing, no GPU** (quick wins to measure, not a fix): Fast (1×) display
  mode draws 4× fewer pixels; KWin's QPainter backend (`KWIN_COMPOSE=Q`) skips OpenGL
  emulation; `LP_NUM_THREADS` caps llvmpipe threads. Untested here.

## Comparison

| | VZ as is | **Own GPU in VZ** | libkrun | QEMU |
|---|---|---|---|---|
| GPU for KWin / Firefox | No | Yes (VirGL), shown for Hyprland | Vulkan; GL via Zink unproven | Yes (VirGL), shown for KDE |
| Keeps suspend | Yes | Not with the GPU on | No | Not with GL on |
| Keeps Rosetta, sound, virtiofs, vsock | Yes | Yes | No Rosetta, no sound | No Rosetta |
| One self-contained app | Yes | Yes (+ bundled dylibs) | Helper per VM | QEMU binary per VM (GPL) |
| Mac requirement | any | macOS 27 | macOS 14 | macOS 15 (kdevm) |
| Work for deskvm | none | medium (new device + view) | large (new engine) | large (new engine) |
| Maturity | — | months, 3 small projects | years (compute focus) | years, many patches |

## Recommendation

Go with **option 2: our own virtio-gpu as a VZ custom device**, VirGL first (KWin, Firefox,
GL apps), Venus later on the same device (Vulkan apps, maybe Zink). Keep the VZ 2D path as the
default and the fallback. Do not adopt libkrun or QEMU as the engine; reuse their open-source
knowledge (libkrun's virtio-gpu code, RiftVM's and vzgpu's findings, vzgpu's virglrenderer
fence patch).

The backlog's earlier plan (embed libkrun-efi) predates macOS 27's custom devices; option 2
keeps every VZ feature and the single-process design, which libkrun cannot.

### Smallest next step: device probe (done 2026-12-15, see below)

Goal: prove, with no third-party code, that deskvm can add a virtio-gpu custom device from
Rust/objc2 and that the guest kernel accepts it with blob memory.

1. In a throwaway root (`DESKVM_ROOT=~/vms-gpu`), a Fedora VM.
2. Hidden `vm.conf` key `gpu=probe`: `build_configuration` keeps VZ's 2D graphics device (the
   desktop stays as today) and adds a `VZCustomVirtioDeviceConfiguration`: `deviceID` 16, PCI
   class 0x03 (display) / 0x80, 2 queues (control, cursor), features `RESOURCE_BLOB`,
   `CONTEXT_INIT`, `BLOB_ALIGNMENT`, config `num_scanouts=0, num_capsets=0,
   blob_alignment=16384`, one shared region (ID 1, 1 GiB). The delegate answers the control
   queue with "unsupported" for everything except `GET_DISPLAY_INFO`/`GET_CAPSET_INFO`.
   Hand-written objc2 declarations for the macOS 27 classes.
3. Pass when: the guest's `dmesg | grep virtio_gpu` lists `+resource_blob +host_visible
   +context_init +blob_alignment`, a second `/dev/dri/renderD*` appears, and the 2D desktop is
   unaffected. Also record: `rpm -q kernel mesa-vulkan-drivers` in the guest, and what
   `saveMachineState` does with the device present (`supportsSaveRestore = false`).
4. About a day. Nothing to download.

Next steps after the probe, in order: (a) link virglrenderer and advertise the Venus capset
(needs a virglrenderer build with KosmicKrisp: downloads that may hit the org's package
curation, so ask the owner first); pass = guest `vulkaninfo --summary` shows `Virtio-GPU Venus
(Apple M4 Pro)`. (b) VirGL on ANGLE plus a scanout in a deskvm `CAMetalLayer` view; turn KWin
compositing on and compare KWin's CPU while scrolling Firefox against today's 1.3-3 cores.
(c) Input, resize, suspend policy, then the Hardware tab setting.

## What was built (2026-12-15)

The recommendation above, VirGL only. A Debian VM with **Library → Hardware → Display →
Graphics → Draw with the Mac GPU** (`deskvm gpu NAME on`, `vm.conf` `gpu=virgl`) gets a second
virtio-gpu next to VZ's 2D one. KWin composites on it, virglrenderer turns the guest's OpenGL
into Apple OpenGL, and the frames show over the VM window.

How a frame travels:

1. KWin (guest) draws with Mesa's virgl driver. Mesa sends Gallium commands down the virtio-gpu
   control queue of our device (`src/gpu.rs`, a `VZCustomVirtioDevice` delegate on its own
   dispatch queue).
2. `src/virgl.rs` hands each command to virglrenderer (`dlopen`ed from
   `deskvm.app/Contents/Frameworks`). virglrenderer translates the shaders to GLSL and draws
   with Apple's OpenGL 4.1 core (CGL), i.e. on the Mac GPU. Fenced commands are answered when
   their GL fence signals (`virgl_renderer_poll` on a 500 µs timer while any are waiting).
3. When KWin flips (`RESOURCE_FLUSH` of the scanout resource), the scanout's GL texture is
   copied on the GPU into an IOSurface; the IOSurface becomes the contents of a layer that
   covers the VZ view. The VZ view stays underneath for keyboard and mouse (the overlay passes
   hit tests through), so input needed no new code.
4. Display size: the window's size goes to the guest as display info plus a config-change
   event, as for VZ's own display; KWin follows it in Desktop and Apps mode.

Guest side: `deskvm-session-loop` points KWin at the card whose virtio device has the VirGL
feature (`KWIN_DRM_DEVICES`) and draws the cursor in software (`KWIN_FORCE_SW_CURSOR`: the
device has no cursor plane yet). Without the device it does nothing.

Measured on an M4 Pro, Debian 13 VM at 3024×1606, glmark2 `build` (a 3D animation) in a window,
KWin's CPU over 10 s (100% = one core):

| | Without GPU (llvmpipe) | With the Mac GPU |
| --- | --- | --- |
| Desktop, idle | 0% | 0% |
| Desktop, 1280×800 animated window | 116% (glmark2 344 fps) | 16–19% (glmark2 880–1300 fps) |
| Apps mode, idle | 1.1% | 0.7% |
| Apps mode, 800×600 animated window streamed to the Mac | 82% | 13.5% |

Answers to the open questions below, as far as this build goes:

- Display-change events from a custom device work (`updateDeviceSpecificConfiguration`, which
  must be called on the device's queue).
- Input: unchanged, VZ's view and devices handle it.
- Suspend: VZ refuses to save a VM with a custom device that does not support it, so a GPU VM
  shuts down instead of suspending. (The probe device supports save and restore; with VirGL the
  GPU state would have to be saved too.)
- Apple's OpenGL 4.1, not ANGLE: no extra library. With deskvm's changes to virglrenderer
  (`tools/gpu/virglrenderer-macos.patch`, its header lists them) the guest gets OpenGL 4.1 core
  and compatibility with 4x multisampling, and KWin, Plasma and Firefox's hardware WebRender
  draw correctly. The gaps it covers: the core-profile GLSL compiler lists no extension that is
  core in its versions and rejects `#version 130`; no ARB_vertex_attrib_binding (integer vertex
  inputs were read as floats); no ARB_texture_storage_multisample (the guest saw no multisample
  format and fell back to OpenGL 2.1); `GL_ALIASED_POINT_SIZE_RANGE` is an error in the core
  profile; no ARB_clear_texture.
- Share-group visibility: a CGL context's commands are not seen by the other contexts until it
  flushes, and `CGLSetCurrentContext` does not flush. `src/virgl.rs` flushes on every switch,
  and after each batch of device work flushes and leaves no context current (the device queue
  runs on changing worker threads).

Building: `tools/gpu/build-deps.sh` builds libepoxy and virglrenderer from pinned sources with
that patch into `target/gpu/lib`; `build.sh` copies both into the app. Without them the setting
is not offered.

### Apps mode windows on the GPU (protocol v3)

At first Apps mode still sent pixels: KWin read each window back from the GPU into shared
memory, `deskvm-coherence` compared it with the last frame on the CPU and sent the changed boxes
over vsock, and DeskVM copied them into IOSurfaces. For an animated Firefox window at 2946×1530
that was 493 MB/s, the guest shown 31 frames a second while Firefox drew 60.

Now the guest asks KWin for GPU buffers (DMA-BUF) and sends only the buffer's virtio-gpu
resource id (GpuFrame, docs/SEAMLESS-APPS.md). DeskVM looks the resource up in virglrenderer and
copies the window's crop on the GPU into an IOSurface (three per window, skipping one still on
screen), then answers GpuDone so the guest returns the buffer to KWin. Windows of Mac app
shortcuts live in their own process: they get the IOSurface itself as a Mach port, never the
pixels. In Apps mode the hidden desktop's picture is not copied on each flush (once when the
desktop window comes back). While a VM runs DeskVM holds a latency-critical activity, so App Nap cannot throttle it
when all its windows belong to Mac app processes, and the GPU queue and window stream threads
run at the user-interactive QoS.

Measured on the M4 Pro, Firefox animation benchmark (`fps=60` in the guest) in a 2946×1530 Mac
app window, 5 s:

| | Pixels (protocol v2) | GPU buffers (v3) |
| --- | --- | --- |
| Pictures shown | 31/s | 52–55/s |
| Pixels over vsock | 493 MB/s | 0 |
| DeskVM | 69% | 15–22% |
| Virtualization process | 129% | 26–36% |
| deskvm-coherence (guest) | 22% | 1% |

KWin itself now hands over 46–55 pictures a second (the guest counts them with `--verbose`), so
the rest of the gap to 60 is in the guest's frame. `deskvm` `appstats` shows the device: about
520 fences a second, each waiting about 1.6 ms for the GPU (polling every 100 µs instead of
500 µs made no difference), the queue busy 9%.

Debian VMs get `deskvm-coherence` from the Debian template, which does not have protocol v3
yet: such a guest keeps sending pixels until the template is rebuilt or the helper is updated.

### The display's refresh rate (EDID)

Without an EDID, the guest kernel offers virtio-gpu displays only at 60 Hz (CVT modes), and KWin
paces everything by the output's rate: its frames, the frame callbacks apps draw by, and the
window captures of Apps mode (`maxFramerate` is the output's whole hertz; frames that come sooner
than `1000 / rate` ms after the last one wait). So Apps mode topped out near 60 frames a second.

The virgl device now offers `VIRTIO_GPU_F_EDID` and answers `GET_EDID` (`src/virgl.rs` `edid`):
an EDID 1.4 block named DeskVM, and a DisplayID extension with one Type I timing at the display's
size and the fastest Mac screen's refresh rate (`NSScreen.maximumFramesPerSecond`, 120 on a
ProMotion screen, 60 on most external ones). The base block's own timing field tops out at a
655 MHz pixel clock, too low for 3024×1964 at 120 Hz. The guest re-reads the EDID on every display
change, so the one mode always matches the window. The manufacturer and product stay the same at
every size, so KWin keeps the output's settings.

Measured on the owner's Debian VM (M4 Pro, 120 Hz screen), Apps mode, frames a second KWin hands
to the stream:

| | 60 Hz display | 120 Hz display |
| --- | --- | --- |
| es2gears (draws as fast as frame callbacks come) | 58 | 105–110 |
| Chrome, requestAnimationFrame canvas | not measured | 106 (the page counts 140) |
| Firefox, CSS animation and the owner's animated page | not measured | 96–110 |
| Firefox, requestAnimationFrame | 52–55 | 60 |

Firefox's own page timer stays at 60: its page refresh driver ticks on Firefox's 60 Hz global
timer, though the window's Wayland vsync source gets real frame callbacks about 142 times a
second (Firefox's `WidgetWayland` log). Firefox's compositor follows the window, so scrolling
and CSS animations get the higher rate. Firefox's `layout.frame_rate=120` lifts the page timer to
120; DeskVM does not set per-app preferences.

Two things keep apps below a steady 120, both outside DeskVM:

- virtio-gpu has no vblank. The kernel completes each page flip as soon as it is committed, and
  for virgl (non-blob) scanout buffers it does not even wait for the host's answer to the flush,
  so the host cannot pace the guest to the Mac's vsync. KWin schedules from those early
  timestamps and runs its output about a quarter faster than the mode (apps get ~140–150 frame
  callbacks a second at 120 Hz, ~68 at 60 Hz).
- KWin's capture throttle is `1000 / rate` whole milliseconds (8 ms at 120 Hz). Frames arriving
  faster wait for a timer, which delivers about 110 a second.

Cost, Apps mode with the owner's two Firefox windows, one of them a page that animates all the
time (~105 frames a second): DeskVM 31%, the Virtualization process 66% of a core; with es2gears
streaming too, 57% and 101%. That is about twice dev.49's cost at about twice its frames.
Desktop mode copies the scanout on every guest flush (about 125–160 a second at 120 Hz while
something animates); not measured in Desktop mode yet.

Not done: Venus (Vulkan), blob resources, a cursor plane, saving GPU state for suspend, other
distributions (Omarchy's Hyprland would need its own device selection).

## Open questions

- Can a custom device raise a display-change event the guest sees (`update(_:)` +
  config interrupt), so the display follows the window? RiftVM gave up and fixed the size.
- Does `VZVirtualMachineView` forward keyboard and mouse to VZ's USB devices when the VM has no
  VZ graphics device?
- What does `saveMachineState` do when a custom device has `supportsSaveRestore = false`?
- ANGLE (GLES 3 on Metal) or Apple's deprecated OpenGL 4.1 under virglrenderer: which gives
  KWin and Firefox the better GL? RiftVM uses ANGLE; try-omarchy uses native OpenGL. Answered
  for now: Apple's OpenGL 4.1 with the patch gives the guest OpenGL 4.1 and runs both.
- Is Fedora 43 at Mesa 26.2.4+ and kernel 7.2+ yet? (Needed only for Venus.)

## Sources

Apple
- WWDC22 session 10002, "Create macOS or Linux virtual machines" (Virtio GPU 2D):
  https://developer.apple.com/videos/play/wwdc2022/10002/
- WWDC26 session 224, "Expand the capabilities of your Virtualization app" (custom Virtio):
  https://developer.apple.com/videos/play/wwdc2026/224/
- `VZCustomVirtioDevice`, `VZCustomVirtioDeviceConfiguration`, `VZVirtioSharedMemoryRegion`,
  `VZGuestMemoryMapping` (macOS 27.0):
  https://developer.apple.com/documentation/virtualization/vzcustomvirtiodevice
- `VZVirtioGraphicsDeviceConfiguration` (macOS 13.0), `VZMacGraphicsDeviceConfiguration`
  (macOS 12.0): https://developer.apple.com/documentation/virtualization

Custom-device projects
- RiftVM: https://github.com/riftvm/riftvm and
  https://medium.com/@everettjf/riftvm-running-3d-accelerated-omarchy-on-a-mac-with-macos-27s-custom-virtio-3f845e1dd08e
- vzgpu: https://github.com/Quiet-Wolfe/vzgpu
- metal-virtio: https://github.com/defilantech/metal-virtio

libkrun / krunkit
- libkrun (README, `include/libkrun.h` at v1.19.8 and main, `libkrun_display.h`,
  `libkrun_input.h`, `src/devices/src/virtio/gpu/virtio_gpu.rs`, `docs/workloads.md`,
  `docs/building.md`): https://github.com/containers/libkrun
- libkrun PR #886, blob alignment (merged 2026-10-01): https://github.com/libkrun/libkrun/pull/886
- krunkit (`src/context.rs`, `docs/usage.md`): https://github.com/containers/krunkit
- krunkit issue #114 (16 KiB mapping failure): https://github.com/containers/krunkit/issues/114
- Homebrew tap (libkrun 1.19.8, virglrenderer-krun 0.10.4e): https://github.com/slp/homebrew-krun
- Sergio López, "Enabling containers to access the GPU on macOS" (2024-03-06):
  https://sinrega.org/2024-03-06-enabling-containers-gpu-macos/
- "GPU in a Linux VM on Apple Silicon" (2026-10-30):
  https://gruchalski.com/posts/2026-10-30-gpu-in-a-vm-on-apple-silicon/

Linux and Mesa
- Linux commit 7b5121c3374e "drm/virtio: support VIRTIO_GPU_F_BLOB_ALIGNMENT":
  https://github.com/torvalds/linux/commit/7b5121c3374e
- Mesa MR !44783 "venus: honor the virtio-gpu blob alignment":
  https://gitlab.freedesktop.org/mesa/mesa/-/merge_requests/44783 ; release notes 26.2.4 and
  26.3.0: https://docs.mesa3d.org/relnotes.html
- Fedora package versions (mdapi, 2026-12-09): https://mdapi.fedoraproject.org/f44/pkg/mesa-vulkan-drivers
- KWin 6.7 udmabuf + virgl freeze: https://github.com/Benehiko/vee/issues/182

Vulkan on Metal
- KosmicKrisp: https://www.lunarg.com/products/kosmickrisp/ ; Vulkan 1.4 conformance:
  https://www.khronos.org/news/archives/kosmickrisp-achieves-vulkan-1.4-conformance-on-apple-silicon
- Khronos, "From Portability to Conformance" (MoltenVK deprecated, 2026-11-25):
  https://www.khronos.org/blog/from-portability-to-conformance-a-new-chapter-for-layered-vulkan-on-apple

QEMU
- QEMU `hw/display/virtio-gpu-gl.c` (v11.1.1): https://github.com/qemu/qemu
- kdevm (KDE Plasma on patched QEMU + VirGL on a Mac): https://github.com/charles-hood/kdevm
- try-omarchy (the patched QEMU): https://github.com/omacom/try-omarchy
