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
//! The objc2 crates predate macOS 27, so the classes are declared here and called with
//! `msg_send!`. The framework calls the delegates on our own serial queue.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, Bool, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, ClassType, DefinedClass, define_class, extern_class, extern_protocol, msg_send};
use objc2_foundation::{NSArray, NSData, NSError};
use objc2_virtualization::VZVirtualMachineConfiguration;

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
            self.log("device created");
        }
    }

    unsafe impl VZCustomVirtioDeviceDelegate for GpuDevice {
        #[unsafe(method(customVirtioDevice:didReceiveNotificationForQueue:))]
        fn notified(&self, _device: &VZCustomVirtioDevice, queue: &VZVirtioQueue) {
            self.drain(queue);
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
    fn create(log: PathBuf) -> Retained<Self> {
        let this = Self::alloc().set_ivars(GpuIvars { log, seen: Mutex::new(Vec::new()) });
        unsafe { msg_send![super(this), init] }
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
            let len: usize = unsafe { msg_send![&*el, readBuffersAvailableByteCount] };
            let req = if len == 0 {
                Vec::new()
            } else {
                let data: Option<Retained<NSData>> = unsafe {
                    msg_send![&*el, readBytesWithExactLength: len, error: std::ptr::null_mut::<*mut NSError>()]
                };
                data.map(|d| d.to_vec()).unwrap_or_default()
            };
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
        0x0104 => "RESOURCE_FLUSH",
        0x0200 => "CTX_CREATE",
        0x020c => "RESOURCE_CREATE_BLOB",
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
    let mut c = Vec::with_capacity(20);
    for v in [0u32, 0, num_scanouts, num_capsets, BLOB_ALIGNMENT] {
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

/// Adds the probe device to a VM configuration (Stage 1).
pub fn add_probe(conf: &VZVirtualMachineConfiguration, dir: &Path) -> Result<(), String> {
    if !supported() {
        return Err("gpu=probe needs macOS 27 (custom Virtio devices)".into());
    }
    let device = GpuDevice::create(dir.join("gpu.log"));
    device.log("probe: configuring virtio-gpu custom device");
    let queue = DispatchQueue::new("io.github.sofmase.deskvm.gpu", None);
    unsafe {
        let dc: Retained<VZCustomVirtioDeviceConfiguration> = msg_send![VZCustomVirtioDeviceConfiguration::class(), new];
        let _: () = msg_send![&*dc, setDeviceID: VIRTIO_ID_GPU];
        let _: () = msg_send![&*dc, setPCIClassID: PCI_CLASS_DISPLAY];
        let _: () = msg_send![&*dc, setPCISubclassID: PCI_SUBCLASS_OTHER];
        let _: () = msg_send![&*dc, setVirtioQueueCount: QUEUES];
        let optional: Retained<VZVirtioFeatureSet> = msg_send![&*dc, optionalFeatures];
        let _: () = msg_send![&*optional, setSubset0: F_RESOURCE_BLOB | F_CONTEXT_INIT | F_BLOB_ALIGNMENT];

        let bytes = NSData::with_bytes(&device_config(0, 0));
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
        let _: () = msg_send![&*dc, setSharedMemoryRegions: &*NSArray::from_retained_slice(&[region])];

        let provider: Retained<VZCustomVirtioDeviceDelegateProvider> = msg_send![
            VZCustomVirtioDeviceDelegateProvider::alloc(),
            initWithDeviceQueue: &*queue,
            delegate: &*device
        ];
        let _: () = msg_send![&*dc, setProvider: &*provider];
        let _: () = msg_send![&*dc, setSupportsSaveRestore: true];
        let _: () = msg_send![conf, setCustomVirtioDevices: &*NSArray::from_retained_slice(&[dc])];
    }
    let mut keep = KEEP.lock().unwrap();
    keep.retain(|k| k.dir != dir);
    keep.push(Keep { dir: dir.to_path_buf(), _device: device, _queue: queue });
    Ok(())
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
