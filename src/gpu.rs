//! Our own virtio-gpu inside Virtualization.framework (macOS 27 custom Virtio devices).
//! See docs/GPU.md for the plan. Stage 1, the probe (`gpu=probe` in vm.conf):
//!
//! - VZ's own 2D graphics device stays, so the desktop is unchanged.
//! - Beside it, a custom Virtio device with ID 16 (GPU) and no scanouts, offering the blob,
//!   context and blob-alignment features and a host-visible shared memory region. The guest's
//!   stock `virtio_gpu` driver should bind to it and create a render node.
//! - The control queue answers the few commands a driver sends at probe time; everything else
//!   is refused (`ERR_UNSPEC`). Every event goes to `<vm>/gpu.log`.
//!
//! Stage 2 (`gpu=virgl`): the same device offers the VirGL capsets and renders the guest's
//! OpenGL through virglrenderer (src/virgl.rs); still no scanouts, so the desktop is unchanged.
//!
//! The objc2 crates predate macOS 27, so the classes are declared here and called with
//! `msg_send!`. The framework calls the delegates on our own serial queue.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, Bool, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, ClassType, DefinedClass, Message, define_class, extern_class, extern_protocol, msg_send};
use objc2_foundation::{NSArray, NSData, NSError};
use objc2_virtualization::VZVirtualMachineConfiguration;

use crate::virgl::{self, Pending, Reply};
use objc2::MainThreadOnly;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSView;
use objc2_foundation::{MainThreadMarker, NSPoint};

/// Virtio device ID of a GPU.
const VIRTIO_ID_GPU: u16 = 16;
/// PCI class 0x03 (display controller), subclass 0x80 (other).
const PCI_CLASS_DISPLAY: u8 = 0x03;
const PCI_SUBCLASS_OTHER: u8 = 0x80;
/// Queue 0 carries control commands, queue 1 cursor updates.
const QUEUES: u16 = 2;

// Feature bits (virtio-gpu, plus Linux 7.2's blob alignment).
pub const F_VIRGL: u32 = 1 << 0;
pub const F_EDID: u32 = 1 << 1;
pub const F_RESOURCE_UUID: u32 = 1 << 2;
pub const F_RESOURCE_BLOB: u32 = 1 << 3;
pub const F_CONTEXT_INIT: u32 = 1 << 4;
pub const F_BLOB_ALIGNMENT: u32 = 1 << 5;

/// Shared memory region the guest maps host-visible blobs from (VIRTIO_GPU_SHM_ID_HOST_VISIBLE).
const SHM_ID_HOST_VISIBLE: u8 = 1;
const SHM_SIZE: u64 = 1 << 30;
/// macOS maps memory in 16 KiB pages: blobs the Mac maps into the guest must be aligned to it.
const BLOB_ALIGNMENT: u32 = 16 * 1024;

// Control commands and responses (virtio-gpu spec 5.7.6).
const CMD_GET_DISPLAY_INFO: u32 = 0x0100;
const CMD_GET_CAPSET_INFO: u32 = 0x0108;
const CMD_GET_CAPSET: u32 = 0x0109;
const CMD_GET_EDID: u32 = 0x010a;
const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
const RESP_ERR_UNSPEC: u32 = 0x1200;
const FLAG_FENCE: u32 = 1 << 0;
const FLAG_INFO_RING_IDX: u32 = 1 << 1;
/// `struct virtio_gpu_ctrl_hdr`: type, flags, fence_id, ctx_id, ring_idx, padding.
const HDR_LEN: usize = 24;
const MAX_SCANOUTS: usize = 16;

extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZCustomVirtioDeviceConfiguration"]
    pub struct VZCustomVirtioDeviceConfiguration;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZCustomVirtioDevice"]
    pub struct VZCustomVirtioDevice;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZCustomVirtioDeviceDelegateProvider"]
    pub struct VZCustomVirtioDeviceDelegateProvider;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZVirtioFeatureSet"]
    pub struct VZVirtioFeatureSet;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZNegotiatedVirtioFeatureSet"]
    pub struct VZNegotiatedVirtioFeatureSet;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZVirtioDeviceSpecificConfiguration"]
    pub struct VZVirtioDeviceSpecificConfiguration;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZVirtioSharedMemoryRegionConfiguration"]
    pub struct VZVirtioSharedMemoryRegionConfiguration;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZVirtioQueue"]
    pub struct VZVirtioQueue;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZVirtioQueueElement"]
    pub struct VZVirtioQueueElement;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "VZGuestMemoryMapping"]
    pub struct VZGuestMemoryMapping;
);

extern_protocol!(
    #[name = "VZCustomVirtioDeviceConfigurationDelegate"]
    pub unsafe trait VZCustomVirtioDeviceConfigurationDelegate: NSObjectProtocol {}
);
extern_protocol!(
    #[name = "VZCustomVirtioDeviceDelegate"]
    pub unsafe trait VZCustomVirtioDeviceDelegate: NSObjectProtocol {}
);

/// Whether this Mac's Virtualization.framework has custom Virtio devices (macOS 27+).
pub fn supported() -> bool {
    AnyClass::get(c"VZCustomVirtioDeviceConfiguration").is_some()
}

pub struct GpuIvars {
    log: PathBuf,
    /// Command types already logged, so a busy queue does not flood gpu.log.
    seen: Mutex<Vec<u32>>,
    /// Stage 2: commands go to virglrenderer instead of the probe's answers.
    virgl: bool,
    /// The serial queue the framework calls us on (fence polls are scheduled on it).
    queue: Mutex<Option<DispatchRetained<DispatchQueue>>>,
    /// The device, for fence polls that run outside a delegate call.
    device: Mutex<Option<Retained<VZCustomVirtioDevice>>>,
    /// Fenced control commands waiting for their fence.
    pending: Mutex<Vec<Pending<Retained<VZVirtioQueueElement>>>>,
    /// A fence poll is scheduled.
    polling: AtomicBool,
    /// The display-changed event is raised in the device config.
    display_event: AtomicBool,
    /// Apps mode: the desktop window is hidden, so the display's picture is not copied.
    hidden: AtomicBool,
}

/// The newest frame of each VM (by VM folder) not yet on screen.
static FRAMES: std::sync::LazyLock<Mutex<std::collections::HashMap<PathBuf, crate::apps::Surface>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

thread_local! {
    /// Main thread: the view each VM's frames go to.
    static VIEWS: std::cell::RefCell<std::collections::HashMap<PathBuf, Retained<NSView>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

define_class!(
    /// The VM picture from our virtio-gpu, laid over VZ's view. It takes no mouse events, so
    /// clicks and the pointer still reach VZ's view (and its USB keyboard and mouse) below.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeskVMGpuView"]
    pub struct GpuView;

    impl GpuView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

/// Lays the GPU picture over `under` (VZ's view) for the VM in `dir`.
pub fn attach_view(dir: &Path, under: &NSView, mtm: MainThreadMarker) {
    let view: Retained<GpuView> = unsafe { msg_send![GpuView::alloc(mtm), initWithFrame: under.bounds()] };
    view.setWantsLayer(true);
    view.setAutoresizingMask(
        objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    unsafe {
        let layer: *mut AnyObject = msg_send![&*view, layer];
        if let Some(layer) = layer.as_ref() {
            let gravity = objc2_foundation::NSString::from_str("resize");
            let _: () = msg_send![layer, setContentsGravity: &*gravity];
            let _: () = msg_send![layer, setOpaque: true];
        }
    }
    under.addSubview(&view);
    VIEWS.with(|v| v.borrow_mut().insert(dir.to_path_buf(), Retained::into_super(view)));
}

/// The window's display size changed: offer the guest the new size and tell it.
pub fn set_display_size(dir: &Path, w: u32, h: u32) {
    if virgl::with_state(|r| r.display == (w, h)).unwrap_or(true) {
        return;
    }
    virgl::with_state(|r| r.display = (w, h));
    let keep = KEEP.lock().unwrap();
    let Some(k) = keep.iter().find(|k| k.dir == dir) else { return };
    // VZ asserts that device calls come from the device's own queue; this runs on main.
    let Some(queue) = k._device.ivars().queue.lock().unwrap().clone() else { return };
    let dev = Owned(k._device.clone());
    queue.exec_async(move || {
        let dev = dev;
        dev.0.set_config(true);
    });
}

/// The VM `name` draws with the Mac GPU (its window pictures may name GPU resources).
pub fn is_virgl(name: &str) -> bool {
    KEEP.lock().unwrap().iter().any(|k| k._device.ivars().virgl && k.dir.file_name().is_some_and(|n| n == name))
}

/// Apps mode hides the desktop window: stop copying the display's picture (the GPU time goes to
/// the guest's windows instead), and show the current one again when the window comes back.
pub fn set_display_hidden(dir: &Path, hidden: bool) {
    let keep = KEEP.lock().unwrap();
    let Some(k) = keep.iter().find(|k| k.dir == dir) else { return };
    if k._device.ivars().hidden.swap(hidden, Ordering::Relaxed) == hidden || hidden {
        return;
    }
    let Some(queue) = k._device.ivars().queue.lock().unwrap().clone() else { return };
    let dev = Owned(k._device.clone());
    queue.exec_async(move || {
        let dev = dev;
        if let Some(frame) = virgl::with(|r| r.present_scanout()).flatten() {
            dev.0.show(frame);
        }
    });
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "DeskVMGpuDevice"]
    #[ivars = GpuIvars]
    pub struct GpuDevice;

    unsafe impl NSObjectProtocol for GpuDevice {}

    unsafe impl VZCustomVirtioDeviceConfigurationDelegate for GpuDevice {
        #[unsafe(method(customVirtioConfiguration:didCreateDevice:))]
        fn did_create(&self, _conf: &VZCustomVirtioDeviceConfiguration, device: &VZCustomVirtioDevice) {
            // The device holds its delegate weakly; `KEEP` holds us.
            unsafe {
                let _: () = msg_send![device, setDelegate: self];
            }
            *self.ivars().device.lock().unwrap() = Some(device.retain());
            self.log("device created");
        }
    }

    unsafe impl VZCustomVirtioDeviceDelegate for GpuDevice {
        #[unsafe(method(customVirtioDevice:didReceiveNotificationForQueue:))]
        fn notified(&self, device: &VZCustomVirtioDevice, queue: &VZVirtioQueue) {
            if self.ivars().virgl {
                self.drain_virgl(device, queue);
            } else {
                self.drain(queue);
            }
        }

        #[unsafe(method(customVirtioDeviceDidAcceptDriverOk:))]
        fn driver_ok(&self, device: &VZCustomVirtioDevice) {
            let neg: Option<Retained<VZNegotiatedVirtioFeatureSet>> = unsafe { msg_send![device, negotiatedFeatures] };
            match neg {
                Some(n) => {
                    let (lo, hi): (u32, u32) = unsafe { (msg_send![&*n, subset0], msg_send![&*n, subset1]) };
                    self.log(&format!("driver ok: features {} (bits {lo:#x} {hi:#x})", feature_names(lo)));
                }
                None => self.log("driver ok: no negotiated features"),
            }
        }

        #[unsafe(method(customVirtioDeviceWillStop:))]
        fn will_stop(&self, _device: &VZCustomVirtioDevice) {
            self.log("stop");
        }

        #[unsafe(method(customVirtioDeviceWillPause:))]
        fn will_pause(&self, _device: &VZCustomVirtioDevice) {
            self.log("pause");
        }

        #[unsafe(method(customVirtioDeviceWillResume:))]
        fn will_resume(&self, _device: &VZCustomVirtioDevice) {
            self.log("resume");
        }

        #[unsafe(method(customVirtioDeviceWillReset:))]
        fn will_reset(&self, _device: &VZCustomVirtioDevice) {
            self.log("reset");
            if self.ivars().virgl {
                // The guest starts over: its contexts, resources and waiting fences are gone.
                self.ivars().pending.lock().unwrap().clear();
                virgl::with(|r| r.reset());
            }
        }

        // The probe keeps no state of its own (requests are answered as they come), so a
        // suspend saves nothing for it; the framework keeps the queues. Without these two (and
        // supportsSaveRestore) Virtualization refuses to suspend a VM with a custom device.
        #[unsafe(method(customVirtioDeviceSaveStateForRestore:))]
        fn save_state(&self, _device: &VZCustomVirtioDevice) -> *mut NSData {
            self.log("save state");
            Retained::autorelease_return(NSData::new())
        }

        #[unsafe(method(customVirtioDeviceShouldRestore:saveState:))]
        fn should_restore(&self, _device: &VZCustomVirtioDevice, state: &NSData) -> Bool {
            self.log(&format!("restore ({} bytes)", state.len()));
            Bool::YES
        }
    }
);

impl GpuDevice {
    fn create(log: PathBuf, virgl: bool) -> Retained<Self> {
        let this = Self::alloc().set_ivars(GpuIvars {
            log,
            seen: Mutex::new(Vec::new()),
            virgl,
            queue: Mutex::new(None),
            device: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
            polling: AtomicBool::new(false),
            display_event: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }

    /// Stage 2: runs each control command through virglrenderer. Unfenced answers go back at
    /// once; fenced ones wait in `pending` until virglrenderer signals their fence.
    fn drain_virgl(&self, device: &VZCustomVirtioDevice, queue: &VZVirtioQueue) {
        let index: u16 = unsafe { msg_send![queue, queueIndex] };
        let map = |addr: u64, len: usize| -> Option<(Retained<NSObject>, *mut std::ffi::c_void)> {
            let m: Option<Retained<VZGuestMemoryMapping>> =
                unsafe { msg_send![device, guestMemoryMappingAtPhysicalAddress: addr, length: len] };
            let m = m?;
            let ptr: *mut std::ffi::c_void = unsafe { msg_send![&*m, mutableBytes] };
            Some((Retained::into_super(m), ptr))
        };
        loop {
            let el: Option<Retained<VZVirtioQueueElement>> = unsafe { msg_send![queue, nextElement] };
            let Some(el) = el else { break };
            if index != 0 {
                // Cursor updates: nothing to show yet, and no response.
                unsafe {
                    let _: () = msg_send![&*el, returnToQueue];
                }
                continue;
            }
            let req = read_request(&el);
            let kind = u32::from_le_bytes(req.get(0..4).and_then(|b| b.try_into().ok()).unwrap_or([0; 4]));
            let t0 = std::time::Instant::now();
            let hidden = self.ivars().hidden.load(Ordering::Relaxed);
            let outcome = virgl::with(|r| {
                r.hide_scanout = hidden;
                r.handle(&req, &map)
            });
            virgl::stat(0, 1);
            virgl::stat(1, t0.elapsed().as_micros() as u64);
            let reply = match outcome {
                Some(o) => {
                    if let Some(frame) = o.frame {
                        self.show(frame);
                    }
                    if kind == CMD_GET_DISPLAY_INFO {
                        self.clear_display_event();
                    }
                    o.reply
                }
                None => Reply::Now(virgl::header(&req, RESP_ERR_UNSPEC)),
            };
            if self.first(kind) {
                self.log(&format!("control: {} ({kind:#06x}), {} bytes in", command_name(kind), req.len()));
            }
            match reply {
                Reply::Now(resp) => self.respond(el, &resp),
                Reply::Fenced { response, fence, ctx, ring } => {
                    let mut pending = self.ivars().pending.lock().unwrap();
                    pending.push(Pending::new(el, response, fence, ctx, ring));
                    if self.trace() {
                        let words: Vec<u32> = req[24..].chunks_exact(4).take(12).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                        self.log(&format!(
                            "fence {fence} ctx {ctx} ring {ring:?} for {} {words:?} (waiting {})",
                            command_name(kind),
                            pending.len()
                        ));
                    }
                }
            }
        }
        self.poll_fences();
    }

    /// Answers the fenced commands whose fences signalled, and polls again shortly while any
    /// are still waiting.
    fn poll_fences(&self) {
        // A fence mostly waits on the GPU itself (about 1.6 ms for a desktop frame); polling
        // every 100 µs instead of 500 µs measured no difference.
        const POLL_US: u64 = 500;
        // A device replaced by a restart must not take the new device's fence signals.
        if !KEEP.lock().unwrap().iter().any(|k| std::ptr::eq(&*k._device, self)) {
            return;
        }
        let signals = virgl::poll();
        if !signals.is_empty() && self.trace() {
            self.log(&format!("signalled {signals:?}"));
        }
        let mut done = Vec::new();
        {
            let mut pending = self.ivars().pending.lock().unwrap();
            for sig in signals {
                done.extend(virgl::complete(&mut pending, sig));
            }
        }
        for p in done {
            let waited = p.since.elapsed().as_micros() as u64;
            virgl::stat(3, 1);
            virgl::stat(4, waited);
            virgl::STATS[5].fetch_max(waited, Ordering::Relaxed);
            self.respond(p.element, &p.response);
        }
        if self.ivars().pending.lock().unwrap().is_empty() || self.ivars().polling.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(queue) = self.ivars().queue.lock().unwrap().clone() else { return };
        // The callback owns a reference, so a restart that replaces this device cannot free it
        // under a pending poll.
        let dev = Owned(self.retain());
        let when = dispatch2::DispatchTime::try_from(std::time::Duration::from_micros(POLL_US)).unwrap_or(dispatch2::DispatchTime::NOW);
        let _ = queue.after(when, move || {
            let dev = dev;
            dev.0.ivars().polling.store(false, Ordering::SeqCst);
            dev.0.poll_fences();
        });
    }

    /// Hands a finished frame to the main thread; only the newest waits, so a busy main
    /// thread drops frames instead of queueing them.
    fn show(&self, frame: crate::apps::Surface) {
        let dir = self.dir();
        // Debugging aid: `touch <vm>/gpu-dump` writes the next frame to <vm>/gpu-frame.bmp.
        if std::fs::remove_file(dir.join("gpu-dump")).is_ok() {
            let r = crate::apps::surface_to_bmp(&frame, &dir.join("gpu-frame.bmp"));
            self.log(&format!("frame dump: {r:?}"));
        }
        let first = FRAMES.lock().unwrap().insert(dir.clone(), frame).is_none();
        if first {
            DispatchQueue::main().exec_async(move || {
                let Some(frame) = FRAMES.lock().unwrap().remove(&dir) else { return };
                VIEWS.with(|v| {
                    if let Some(view) = v.borrow().get(&dir) {
                        let scale = view.window().map(|w| w.backingScaleFactor()).unwrap_or(2.0);
                        let layer: *mut AnyObject = unsafe { msg_send![&**view, layer] };
                        if let Some(layer) = unsafe { layer.as_ref() } {
                            crate::apps::show_on_layer(layer, &frame, scale);
                        }
                    }
                });
            });
        }
    }

    /// Logs fences while `<vm>/gpu-trace` exists (a debugging aid).
    fn trace(&self) -> bool {
        self.dir().join("gpu-trace").exists()
    }

    fn dir(&self) -> PathBuf {
        self.ivars().log.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    /// Writes the device config, with the display-changed event raised or not; the framework
    /// sends the guest a config interrupt.
    fn set_config(&self, display_event: bool) {
        let Some(device) = self.ivars().device.lock().unwrap().clone() else { return };
        let capsets = virgl::with_state(|r| r.num_capsets()).unwrap_or(0);
        let bytes = NSData::with_bytes(&device_config_with(display_event as u32, 1, capsets));
        unsafe {
            let spec: Retained<VZVirtioDeviceSpecificConfiguration> = msg_send![
                VZVirtioDeviceSpecificConfiguration::alloc(),
                initWithConfigurationData: &*bytes
            ];
            let done = block2::RcBlock::new(|_err: *mut NSError| {});
            let _: () = msg_send![&*device, updateDeviceSpecificConfiguration: &*spec, completionHandler: &*done];
        }
        self.ivars().display_event.store(display_event, Ordering::SeqCst);
    }

    /// The guest read the new display list: lower the event again.
    fn clear_display_event(&self) {
        if self.ivars().display_event.load(Ordering::SeqCst) {
            self.set_config(false);
        }
    }

    fn respond(&self, el: Retained<VZVirtioQueueElement>, resp: &[u8]) {
        let room: usize = unsafe { msg_send![&*el, writeBuffersAvailableByteCount] };
        if room >= resp.len() {
            let out = NSData::with_bytes(resp);
            let _: Bool = unsafe { msg_send![&*el, writeData: &*out, error: std::ptr::null_mut::<*mut NSError>()] };
        } else {
            self.log(&format!("control: response {} bytes does not fit in {room}", resp.len()));
        }
        unsafe {
            let _: () = msg_send![&*el, returnToQueue];
        }
    }

    fn log(&self, line: &str) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.ivars().log) {
            let _ = writeln!(f, "{secs} {line}");
        }
    }

    /// Takes every waiting element, answers it and gives it back to the guest.
    fn drain(&self, queue: &VZVirtioQueue) {
        let index: u16 = unsafe { msg_send![queue, queueIndex] };
        loop {
            let el: Option<Retained<VZVirtioQueueElement>> = unsafe { msg_send![queue, nextElement] };
            let Some(el) = el else { break };
            let req = read_request(&el);
            if index == 0 {
                if let Some((kind, resp)) = answer(&req) {
                    if self.first(kind) {
                        self.log(&format!("control: {} ({kind:#06x}), {} bytes in", command_name(kind), req.len()));
                    }
                    let room: usize = unsafe { msg_send![&*el, writeBuffersAvailableByteCount] };
                    if room >= resp.len() {
                        let out = NSData::with_bytes(&resp);
                        let _: Bool =
                            unsafe { msg_send![&*el, writeData: &*out, error: std::ptr::null_mut::<*mut NSError>()] };
                    } else {
                        self.log(&format!("control: response {} bytes does not fit in {room}", resp.len()));
                    }
                }
            }
            // Cursor updates (queue 1) have no response.
            unsafe {
                let _: () = msg_send![&*el, returnToQueue];
            }
        }
    }

    fn first(&self, kind: u32) -> bool {
        let mut seen = self.ivars().seen.lock().unwrap();
        if seen.contains(&kind) {
            return false;
        }
        seen.push(kind);
        true
    }
}

/// Everything the guest put in an element's readable buffers.
fn read_request(el: &VZVirtioQueueElement) -> Vec<u8> {
    let len: usize = unsafe { msg_send![el, readBuffersAvailableByteCount] };
    if len == 0 {
        return Vec::new();
    }
    let data: Option<Retained<NSData>> =
        unsafe { msg_send![el, readBytesWithExactLength: len, error: std::ptr::null_mut::<*mut NSError>()] };
    data.map(|d| d.to_vec()).unwrap_or_default()
}

/// The response to one control command, and its type: `None` when the request is too short.
pub fn answer(req: &[u8]) -> Option<(u32, Vec<u8>)> {
    if req.len() < HDR_LEN {
        return None;
    }
    let kind = u32::from_le_bytes(req[0..4].try_into().unwrap());
    let resp = match kind {
        // No scanouts: an empty display list.
        CMD_GET_DISPLAY_INFO => {
            let mut r = header(req, RESP_OK_DISPLAY_INFO);
            r.resize(HDR_LEN + MAX_SCANOUTS * 24, 0);
            r
        }
        _ => header(req, RESP_ERR_UNSPEC),
    };
    Some((kind, resp))
}

/// A response header echoing the request's fence and context.
fn header(req: &[u8], kind: u32) -> Vec<u8> {
    let flags = u32::from_le_bytes(req[4..8].try_into().unwrap()) & (FLAG_FENCE | FLAG_INFO_RING_IDX);
    let mut r = Vec::with_capacity(HDR_LEN);
    r.extend_from_slice(&kind.to_le_bytes());
    r.extend_from_slice(&flags.to_le_bytes());
    r.extend_from_slice(&req[8..24]); // fence_id, ctx_id, ring_idx, padding
    r
}

fn command_name(kind: u32) -> &'static str {
    match kind {
        CMD_GET_DISPLAY_INFO => "GET_DISPLAY_INFO",
        CMD_GET_CAPSET_INFO => "GET_CAPSET_INFO",
        CMD_GET_CAPSET => "GET_CAPSET",
        CMD_GET_EDID => "GET_EDID",
        0x0101 => "RESOURCE_CREATE_2D",
        0x0102 => "RESOURCE_UNREF",
        0x0103 => "SET_SCANOUT",
        0x0104 => "RESOURCE_FLUSH",
        0x0105 => "TRANSFER_TO_HOST_2D",
        0x0106 => "RESOURCE_ATTACH_BACKING",
        0x0107 => "RESOURCE_DETACH_BACKING",
        0x010c => "RESOURCE_CREATE_BLOB",
        0x0200 => "CTX_CREATE",
        0x0201 => "CTX_DESTROY",
        0x0202 => "CTX_ATTACH_RESOURCE",
        0x0203 => "CTX_DETACH_RESOURCE",
        0x0204 => "RESOURCE_CREATE_3D",
        0x0205 => "TRANSFER_TO_HOST_3D",
        0x0206 => "TRANSFER_FROM_HOST_3D",
        0x0207 => "SUBMIT_3D",
        _ => "other",
    }
}

pub fn feature_names(bits: u32) -> String {
    let names = [
        (F_VIRGL, "virgl"),
        (F_EDID, "edid"),
        (F_RESOURCE_UUID, "resource_uuid"),
        (F_RESOURCE_BLOB, "resource_blob"),
        (F_CONTEXT_INIT, "context_init"),
        (F_BLOB_ALIGNMENT, "blob_alignment"),
    ];
    let on: Vec<&str> = names.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n).collect();
    if on.is_empty() { "none".into() } else { on.join(" ") }
}

/// `struct virtio_gpu_config`: events_read, events_clear, num_scanouts, num_capsets, then the
/// blob alignment (read by guests that negotiate F_BLOB_ALIGNMENT).
pub fn device_config(num_scanouts: u32, num_capsets: u32) -> Vec<u8> {
    device_config_with(0, num_scanouts, num_capsets)
}

/// The config with `events_read` set (bit 0: the display list changed).
pub fn device_config_with(events: u32, num_scanouts: u32, num_capsets: u32) -> Vec<u8> {
    let mut c = Vec::with_capacity(20);
    for v in [events, 0, num_scanouts, num_capsets, BLOB_ALIGNMENT] {
        c.extend_from_slice(&v.to_le_bytes());
    }
    c
}

/// What keeps a VM's device delegate and its queue alive (the framework holds both weakly).
struct Keep {
    dir: PathBuf,
    _device: Retained<GpuDevice>,
    _queue: DispatchRetained<DispatchQueue>,
}
// The delegate is only called on its own serial queue; we only hold the references here.
unsafe impl Send for Keep {}

static KEEP: Mutex<Vec<Keep>> = Mutex::new(Vec::new());

/// A device reference handed to a block on the device's own serial queue, the only place the
/// delegate runs.
struct Owned(Retained<GpuDevice>);
unsafe impl Send for Owned {}

/// Adds our virtio-gpu to a VM configuration: the Stage 1 probe, or with `virgl` the Stage 2
/// render node. Returns a note for the VM log.
pub fn add_device(
    conf: &VZVirtualMachineConfiguration,
    dir: &Path,
    virgl: bool,
    display: (u32, u32),
    refresh: u32,
) -> Result<String, String> {
    if !supported() {
        return Err("gpu=probe and gpu=virgl need macOS 27 (custom Virtio devices)".into());
    }
    let device = GpuDevice::create(dir.join("gpu.log"), virgl);
    let (note, capsets) = if virgl {
        let info = match virgl::start() {
            Ok(info) => info,
            // Already running for this VM (a restart in the same deskvm run).
            Err(e) if e.contains("already uses") && KEEP.lock().unwrap().iter().any(|k| k.dir == dir) => {
                virgl::with(|r| r.reset());
                virgl::with(|r| r.info.clone()).unwrap_or_default()
            }
            Err(e) => return Err(format!("gpu=virgl: {e}")),
        };
        let n = virgl::with_state(|r| {
            r.display = display;
            r.refresh = refresh;
            r.num_capsets()
        })
        .unwrap_or(0);
        (info, n)
    } else {
        ("probe".to_string(), 0)
    };
    device.log(&format!("configuring virtio-gpu custom device: {note}"));
    // The guest waits on this queue for every frame: run it at the user-interactive QoS so
    // macOS neither delays nor coalesces its work and fence polls.
    let interactive = DispatchQueue::global_queue(dispatch2::GlobalQueueIdentifier::QualityOfService(dispatch2::DispatchQoS::UserInteractive));
    let queue = DispatchQueue::new_with_target("io.github.sofmase.deskvm.gpu", None, Some(&interactive));
    *device.ivars().queue.lock().unwrap() = Some(queue.clone());
    unsafe {
        let dc: Retained<VZCustomVirtioDeviceConfiguration> = msg_send![VZCustomVirtioDeviceConfiguration::class(), new];
        let _: () = msg_send![&*dc, setDeviceID: VIRTIO_ID_GPU];
        let _: () = msg_send![&*dc, setPCIClassID: PCI_CLASS_DISPLAY];
        let _: () = msg_send![&*dc, setPCISubclassID: PCI_SUBCLASS_OTHER];
        let _: () = msg_send![&*dc, setVirtioQueueCount: QUEUES];
        let optional: Retained<VZVirtioFeatureSet> = msg_send![&*dc, optionalFeatures];
        // EDID carries the refresh rate of the fastest Mac screen (see virgl::edid).
        let features = if virgl { F_VIRGL | F_EDID | F_CONTEXT_INIT } else { F_RESOURCE_BLOB | F_CONTEXT_INIT | F_BLOB_ALIGNMENT };
        let _: () = msg_send![&*optional, setSubset0: features];

        let bytes = NSData::with_bytes(&device_config(virgl as u32, capsets));
        let spec: Retained<VZVirtioDeviceSpecificConfiguration> = msg_send![
            VZVirtioDeviceSpecificConfiguration::alloc(),
            initWithConfigurationData: &*bytes
        ];
        let _: () = msg_send![&*dc, setDeviceSpecificConfiguration: &*spec];

        let region: Retained<VZVirtioSharedMemoryRegionConfiguration> = msg_send![
            VZVirtioSharedMemoryRegionConfiguration::alloc(),
            initWithRegionID: SHM_ID_HOST_VISIBLE,
            size: SHM_SIZE
        ];
        // Host-visible blobs come later; the VirGL node does not use the region yet.
        if !virgl {
            let _: () = msg_send![&*dc, setSharedMemoryRegions: &*NSArray::from_retained_slice(&[region])];
        }

        let provider: Retained<VZCustomVirtioDeviceDelegateProvider> = msg_send![
            VZCustomVirtioDeviceDelegateProvider::alloc(),
            initWithDeviceQueue: &*queue,
            delegate: &*device
        ];
        let _: () = msg_send![&*dc, setProvider: &*provider];
        // The probe has no state; VirGL's GL objects cannot be saved, so such a VM does not suspend.
        let _: () = msg_send![&*dc, setSupportsSaveRestore: !virgl];
        let _: () = msg_send![conf, setCustomVirtioDevices: &*NSArray::from_retained_slice(&[dc])];
    }
    let mut keep = KEEP.lock().unwrap();
    keep.retain(|k| k.dir != dir);
    keep.push(Keep { dir: dir.to_path_buf(), _device: device, _queue: queue });
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(kind: u32, flags: u32, fence: u64) -> Vec<u8> {
        let mut r = Vec::new();
        r.extend_from_slice(&kind.to_le_bytes());
        r.extend_from_slice(&flags.to_le_bytes());
        r.extend_from_slice(&fence.to_le_bytes());
        r.extend_from_slice(&[7, 0, 0, 0, 2, 0, 0, 0]); // ctx_id 7, ring_idx 2
        r
    }

    #[test]
    fn display_info_is_empty_and_echoes_the_fence() {
        let (kind, r) = answer(&req(CMD_GET_DISPLAY_INFO, FLAG_FENCE | 0x80, 42)).unwrap();
        assert_eq!(kind, CMD_GET_DISPLAY_INFO);
        assert_eq!(r.len(), HDR_LEN + 16 * 24);
        assert_eq!(u32::from_le_bytes(r[0..4].try_into().unwrap()), RESP_OK_DISPLAY_INFO);
        assert_eq!(u32::from_le_bytes(r[4..8].try_into().unwrap()), FLAG_FENCE);
        assert_eq!(u64::from_le_bytes(r[8..16].try_into().unwrap()), 42);
        assert_eq!(&r[16..21], &[7, 0, 0, 0, 2]);
        assert!(r[HDR_LEN..].iter().all(|&b| b == 0));
    }

    #[test]
    fn unknown_commands_are_refused_and_short_requests_ignored() {
        let (_, r) = answer(&req(0x020c, 0, 0)).unwrap();
        assert_eq!(r.len(), HDR_LEN);
        assert_eq!(u32::from_le_bytes(r[0..4].try_into().unwrap()), RESP_ERR_UNSPEC);
        assert!(answer(&[0; 8]).is_none());
    }

    #[test]
    fn config_layout() {
        let c = device_config(0, 2);
        assert_eq!(c.len(), 20);
        assert_eq!(u32::from_le_bytes(c[12..16].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(c[16..20].try_into().unwrap()), 16384);
        assert_eq!(feature_names(F_RESOURCE_BLOB | F_BLOB_ALIGNMENT), "resource_blob blob_alignment");
    }
}
