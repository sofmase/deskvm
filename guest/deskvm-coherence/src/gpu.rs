//! The VM's virgl GPU (deskvm's virtio-gpu device). With it, KWin renders each window stream
//! into a GPU buffer that is a texture on the Mac already: this module turns the buffer's
//! DMA-BUF into the host's resource id, so the host can show the texture without the pixels
//! being read back into the guest and copied over vsock.

use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};

/// Linux `_IOWR('d', nr, size)` / `_IOW('d', nr, size)` on the generic ioctl layout.
const fn iowr(nr: u32, size: usize) -> libc::c_ulong {
    ((3u32 << 30) | ((size as u32) << 16) | ((b'd' as u32) << 8) | nr) as libc::c_ulong
}
const fn iow(nr: u32, size: usize) -> libc::c_ulong {
    ((1u32 << 30) | ((size as u32) << 16) | ((b'd' as u32) << 8) | nr) as libc::c_ulong
}

#[repr(C)]
struct DrmVersion {
    major: i32,
    minor: i32,
    patch: i32,
    name_len: usize,
    name: *mut u8,
    date_len: usize,
    date: *mut u8,
    desc_len: usize,
    desc: *mut u8,
}

#[repr(C)]
struct PrimeHandle {
    handle: u32,
    flags: u32,
    fd: i32,
}

#[repr(C)]
struct GemClose {
    handle: u32,
    pad: u32,
}

#[repr(C)]
struct GetParam {
    param: u64,
    value: u64,
}

#[repr(C)]
struct ResourceInfo {
    bo_handle: u32,
    res_handle: u32,
    size: u32,
    blob_mem: u32,
}

const DRM_IOCTL_VERSION: libc::c_ulong = iowr(0x00, std::mem::size_of::<DrmVersion>());
const DRM_IOCTL_GEM_CLOSE: libc::c_ulong = iow(0x09, std::mem::size_of::<GemClose>());
const DRM_IOCTL_PRIME_FD_TO_HANDLE: libc::c_ulong = iowr(0x2e, std::mem::size_of::<PrimeHandle>());
const DRM_IOCTL_VIRTGPU_GETPARAM: libc::c_ulong = iowr(0x40 + 0x03, std::mem::size_of::<GetParam>());
const DRM_IOCTL_VIRTGPU_RESOURCE_INFO: libc::c_ulong = iowr(0x40 + 0x05, std::mem::size_of::<ResourceInfo>());
const VIRTGPU_PARAM_3D_FEATURES: u64 = 1;

pub struct Gpu {
    dev: File,
}

impl Gpu {
    /// The virtio-gpu render node with 3D (virgl), if the VM has one. The Mac's own display
    /// device is a virtio-gpu too, without 3D.
    pub fn open() -> Option<Gpu> {
        for n in 128..136 {
            let Ok(dev) = std::fs::OpenOptions::new().read(true).write(true).open(format!("/dev/dri/renderD{n}")) else {
                continue;
            };
            if driver_name(dev.as_raw_fd()).as_deref() != Some("virtio_gpu") {
                continue;
            }
            let mut has_3d: i32 = 0;
            let mut p = GetParam { param: VIRTGPU_PARAM_3D_FEATURES, value: &mut has_3d as *mut i32 as u64 };
            if unsafe { libc::ioctl(dev.as_raw_fd(), DRM_IOCTL_VIRTGPU_GETPARAM, &mut p) } == 0 && has_3d != 0 {
                return Some(Gpu { dev });
            }
        }
        None
    }

    /// The host resource behind a DMA-BUF of this device, or None.
    pub fn resource(&self, dmabuf: RawFd) -> Option<u32> {
        let fd = self.dev.as_raw_fd();
        let mut h = PrimeHandle { handle: 0, flags: 0, fd: dmabuf };
        if unsafe { libc::ioctl(fd, DRM_IOCTL_PRIME_FD_TO_HANDLE, &mut h) } != 0 {
            return None;
        }
        let mut info = ResourceInfo { bo_handle: h.handle, res_handle: 0, size: 0, blob_mem: 0 };
        let ok = unsafe { libc::ioctl(fd, DRM_IOCTL_VIRTGPU_RESOURCE_INFO, &mut info) } == 0;
        // The handle was only needed for the query; the buffer stays alive through its owner.
        let mut c = GemClose { handle: h.handle, pad: 0 };
        unsafe { libc::ioctl(fd, DRM_IOCTL_GEM_CLOSE, &mut c) };
        (ok && info.res_handle != 0).then_some(info.res_handle)
    }
}

/// Waits (up to `ms`) until the GPU work writing the buffer has finished: the guest kernel
/// signals the buffer's fence only after the host ran KWin's commands for it.
pub fn wait_written(dmabuf: RawFd, ms: i32) {
    let mut p = libc::pollfd { fd: dmabuf, events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut p, 1, ms) };
}

fn driver_name(fd: RawFd) -> Option<String> {
    let mut name = [0u8; 64];
    let mut v = DrmVersion {
        major: 0,
        minor: 0,
        patch: 0,
        name_len: name.len(),
        name: name.as_mut_ptr(),
        date_len: 0,
        date: std::ptr::null_mut(),
        desc_len: 0,
        desc: std::ptr::null_mut(),
    };
    if unsafe { libc::ioctl(fd, DRM_IOCTL_VERSION, &mut v) } != 0 {
        return None;
    }
    let n = v.name_len.min(name.len());
    Some(String::from_utf8_lossy(&name[..n]).into_owned())
}
