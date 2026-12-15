//! Stage 2 of docs/GPU.md: the virtio-gpu 3D commands of our custom device (`gpu=virgl`),
//! rendered on the Mac's GPU by virglrenderer through Apple's OpenGL (CGL, 4.1 core).
//!
//! - virglrenderer is loaded at run time (dlopen), so deskvm builds and runs without it. Looked
//!   for in `DESKVM_VIRGL_LIB`, then the app's Frameworks folder (tools/gpu/build-deps.sh and
//!   build.sh put it there).
//! - virglrenderer keeps global state: one VM per deskvm process may use it.
//! - Everything runs on the device's serial dispatch queue. GCD may move that queue between
//!   threads, so each batch first makes current the GL context virglrenderer last asked for.
//! - A fenced command is answered when its fence signals: virglrenderer reports that from
//!   `virgl_renderer_poll`, which a timer on the queue calls while fences are outstanding.
//! - One scanout (Stage 3): the guest's KWin can draw its desktop here. On each flush of the
//!   scanout resource its GL texture is copied, on the GPU, into an IOSurface the VM window's
//!   layer shows. No blob resources yet.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::NSObject;

// Control commands (virtio-gpu spec 5.7.6.7).
const CMD_GET_DISPLAY_INFO: u32 = 0x0100;
const CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
const CMD_RESOURCE_UNREF: u32 = 0x0102;
const CMD_SET_SCANOUT: u32 = 0x0103;
const CMD_RESOURCE_FLUSH: u32 = 0x0104;
const CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
const CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;
const CMD_RESOURCE_DETACH_BACKING: u32 = 0x0107;
const CMD_GET_CAPSET_INFO: u32 = 0x0108;
const CMD_GET_CAPSET: u32 = 0x0109;
const CMD_GET_EDID: u32 = 0x010a;
const CMD_CTX_CREATE: u32 = 0x0200;
const CMD_CTX_DESTROY: u32 = 0x0201;
const CMD_CTX_ATTACH_RESOURCE: u32 = 0x0202;
const CMD_CTX_DETACH_RESOURCE: u32 = 0x0203;
const CMD_RESOURCE_CREATE_3D: u32 = 0x0204;
const CMD_TRANSFER_TO_HOST_3D: u32 = 0x0205;
const CMD_TRANSFER_FROM_HOST_3D: u32 = 0x0206;
const CMD_SUBMIT_3D: u32 = 0x0207;

const RESP_OK_NODATA: u32 = 0x1100;
const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
const RESP_OK_CAPSET_INFO: u32 = 0x1102;
const RESP_OK_CAPSET: u32 = 0x1103;
const RESP_OK_EDID: u32 = 0x1104;
const RESP_ERR_UNSPEC: u32 = 0x1200;
const RESP_ERR_OUT_OF_MEMORY: u32 = 0x1201;
const RESP_ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
const RESP_ERR_INVALID_CONTEXT_ID: u32 = 0x1204;
const RESP_ERR_INVALID_PARAMETER: u32 = 0x1205;

const FLAG_FENCE: u32 = 1 << 0;
const FLAG_INFO_RING_IDX: u32 = 1 << 1;
const HDR_LEN: usize = 24;
const MAX_SCANOUTS: usize = 16;

/// The capsets offered, by index: VIRGL (1) and VIRGL2 (2).
const CAPSETS: [u32; 2] = [1, 2];

/// A guest gets at most this many backing entries for one resource (a 1 GiB scatter list of
/// 4 KiB pages); more is refused rather than trusted.
const MAX_BACKING_ENTRIES: u32 = 1 << 18;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct IoVec {
    base: *mut c_void,
    len: usize,
}

#[repr(C)]
#[derive(Default)]
struct VirglBox {
    x: u32,
    y: u32,
    z: u32,
    w: u32,
    h: u32,
    d: u32,
}

#[repr(C)]
#[derive(Default)]
struct ResourceCreateArgs {
    handle: u32,
    target: u32,
    format: u32,
    bind: u32,
    width: u32,
    height: u32,
    depth: u32,
    array_size: u32,
    last_level: u32,
    nr_samples: u32,
    flags: u32,
}

#[repr(C)]
struct GlCtxParam {
    version: c_int,
    shared: bool,
    major_ver: c_int,
    minor_ver: c_int,
    compat_ctx: c_int,
}

#[repr(C)]
struct Callbacks {
    version: c_int,
    write_fence: Option<extern "C" fn(*mut c_void, u32)>,
    create_gl_context: Option<extern "C" fn(*mut c_void, c_int, *mut GlCtxParam) -> *mut c_void>,
    destroy_gl_context: Option<extern "C" fn(*mut c_void, *mut c_void)>,
    make_current: Option<extern "C" fn(*mut c_void, c_int, *mut c_void) -> c_int>,
    get_drm_fd: Option<extern "C" fn(*mut c_void) -> c_int>,
    write_context_fence: Option<extern "C" fn(*mut c_void, u32, u32, u64)>,
    get_server_fd: Option<extern "C" fn(*mut c_void, u32) -> c_int>,
    get_egl_display: Option<extern "C" fn(*mut c_void) -> *mut c_void>,
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}
const RTLD_NOW: c_int = 2;
const RTLD_LOCAL: c_int = 4;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLChoosePixelFormat(attribs: *const c_int, pix: *mut *mut c_void, npix: *mut c_int) -> c_int;
    fn CGLCreateContext(pix: *mut c_void, share: *mut c_void, ctx: *mut *mut c_void) -> c_int;
    fn CGLDestroyContext(ctx: *mut c_void) -> c_int;
    fn CGLSetCurrentContext(ctx: *mut c_void) -> c_int;
    fn CGLGetCurrentContext() -> *mut c_void;
    fn CGLTexImageIOSurface2D(
        ctx: *mut c_void,
        target: u32,
        internal_format: u32,
        width: i32,
        height: i32,
        format: u32,
        kind: u32,
        surface: *const c_void,
        plane: u32,
    ) -> c_int;
    fn glGenFramebuffers(n: i32, ids: *mut u32);
    fn glBindFramebuffer(target: u32, fb: u32);
    fn glFramebufferTexture2D(target: u32, attachment: u32, textarget: u32, tex: u32, level: i32);
    fn glBlitFramebuffer(sx0: i32, sy0: i32, sx1: i32, sy1: i32, dx0: i32, dy0: i32, dx1: i32, dy1: i32, mask: u32, filter: u32);
    fn glGenTextures(n: i32, ids: *mut u32);
    fn glDeleteTextures(n: i32, ids: *const u32);
    fn glBindTexture(target: u32, tex: u32);
    fn glFlush();
    fn glColorMask(r: u8, g: u8, b: u8, a: u8);
    fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    fn glClear(mask: u32);
}
const GL_READ_FRAMEBUFFER: u32 = 0x8CA8;
const GL_DRAW_FRAMEBUFFER: u32 = 0x8CA9;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_RECTANGLE: u32 = 0x84F5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_NEAREST: u32 = 0x2600;
const GL_RGBA: u32 = 0x1908;
const GL_BGRA: u32 = 0x80E1;
const GL_UNSIGNED_INT_8_8_8_8_REV: u32 = 0x8367;
const KCGLPFA_ACCELERATED: c_int = 73;
const KCGLPFA_OPENGL_PROFILE: c_int = 99;
const KCGL_OGLP_VERSION_GL4_CORE: c_int = 0x4100;
const KCGLPFA_ALLOW_OFFLINE_RENDERERS: c_int = 96;

/// virglrenderer's entry points, resolved once.
struct Lib {
    init: unsafe extern "C" fn(*mut c_void, c_int, *mut Callbacks) -> c_int,
    poll: unsafe extern "C" fn(),
    reset: unsafe extern "C" fn(),
    get_cap_set: unsafe extern "C" fn(u32, *mut u32, *mut u32),
    fill_caps: unsafe extern "C" fn(u32, u32, *mut c_void),
    context_create: unsafe extern "C" fn(u32, u32, *const c_char) -> c_int,
    context_create_with_flags: unsafe extern "C" fn(u32, u32, u32, *const c_char) -> c_int,
    context_destroy: unsafe extern "C" fn(u32),
    ctx_attach_resource: unsafe extern "C" fn(c_int, c_int),
    ctx_detach_resource: unsafe extern "C" fn(c_int, c_int),
    resource_create: unsafe extern "C" fn(*mut ResourceCreateArgs, *mut IoVec, u32) -> c_int,
    resource_unref: unsafe extern "C" fn(u32),
    resource_attach_iov: unsafe extern "C" fn(c_int, *mut IoVec, c_int) -> c_int,
    resource_detach_iov: unsafe extern "C" fn(c_int, *mut *mut IoVec, *mut c_int),
    submit_cmd: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int,
    transfer_write_iov:
        unsafe extern "C" fn(u32, u32, c_int, u32, u32, *mut VirglBox, u64, *mut IoVec, u32) -> c_int,
    transfer_read_iov: unsafe extern "C" fn(u32, u32, u32, u32, u32, *mut VirglBox, u64, *mut IoVec, c_int) -> c_int,
    create_fence: unsafe extern "C" fn(c_int, u32) -> c_int,
    context_create_fence: unsafe extern "C" fn(u32, u32, u32, u64) -> c_int,
    resource_get_info: unsafe extern "C" fn(c_int, *mut ResourceInfo) -> c_int,
}

#[repr(C)]
#[derive(Default)]
struct ResourceInfo {
    handle: u32,
    virgl_format: u32,
    width: u32,
    height: u32,
    depth: u32,
    flags: u32,
    tex_id: u32,
    stride: u32,
    drm_fourcc: c_int,
    fd: c_int,
}

/// The virglrenderer library this process would load, if one is there.
pub fn library_path() -> Option<PathBuf> {
    library_candidates().into_iter().find(|p| p.is_file())
}

fn library_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("DESKVM_VIRGL_LIB") {
        out.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(contents) = exe.parent().and_then(|p| p.parent()) {
            out.push(contents.join("Frameworks/libvirglrenderer.1.dylib"));
        }
    }
    out
}

impl Lib {
    fn load() -> Result<Lib, String> {
        let path = library_candidates()
            .into_iter()
            .find(|p| p.exists())
            .ok_or("virglrenderer not found (run tools/gpu/build-deps.sh, then build.sh; or set DESKVM_VIRGL_LIB)")?;
        let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        if h.is_null() {
            let why = unsafe { dlerror() };
            let why = if why.is_null() { "unknown".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy().into_owned() };
            return Err(format!("dlopen {}: {why}", path.display()));
        }
        macro_rules! sym {
            ($name:literal) => {{
                let p = unsafe { dlsym(h, concat!($name, "\0").as_ptr().cast()) };
                if p.is_null() {
                    return Err(format!("{} has no {}", path.display(), $name));
                }
                unsafe { std::mem::transmute::<*mut c_void, _>(p) }
            }};
        }
        Ok(Lib {
            init: sym!("virgl_renderer_init"),
            poll: sym!("virgl_renderer_poll"),
            reset: sym!("virgl_renderer_reset"),
            get_cap_set: sym!("virgl_renderer_get_cap_set"),
            fill_caps: sym!("virgl_renderer_fill_caps"),
            context_create: sym!("virgl_renderer_context_create"),
            context_create_with_flags: sym!("virgl_renderer_context_create_with_flags"),
            context_destroy: sym!("virgl_renderer_context_destroy"),
            ctx_attach_resource: sym!("virgl_renderer_ctx_attach_resource"),
            ctx_detach_resource: sym!("virgl_renderer_ctx_detach_resource"),
            resource_create: sym!("virgl_renderer_resource_create"),
            resource_unref: sym!("virgl_renderer_resource_unref"),
            resource_attach_iov: sym!("virgl_renderer_resource_attach_iov"),
            resource_detach_iov: sym!("virgl_renderer_resource_detach_iov"),
            submit_cmd: sym!("virgl_renderer_submit_cmd"),
            transfer_write_iov: sym!("virgl_renderer_transfer_write_iov"),
            transfer_read_iov: sym!("virgl_renderer_transfer_read_iov"),
            create_fence: sym!("virgl_renderer_create_fence"),
            context_create_fence: sym!("virgl_renderer_context_create_fence"),
            resource_get_info: sym!("virgl_renderer_resource_get_info"),
        })
    }
}

// --- GL contexts for virglrenderer (CGL) ---------------------------------------------------

/// The GL state the callbacks share: the pixel format, a root context of our own that every
/// other context shares objects with (virglrenderer's and the presenter's; it is never handed
/// to virglrenderer, so a device reset that destroys virglrenderer's contexts keeps the share
/// group the presenter reads from) and the context virglrenderer last made current.
struct Gl {
    pix: usize,
    first: usize,
    current: usize,
}
static GL: Mutex<Gl> = Mutex::new(Gl { pix: 0, first: 0, current: 0 });

extern "C" fn create_gl_context(_cookie: *mut c_void, _scanout: c_int, param: *mut GlCtxParam) -> *mut c_void {
    let p = unsafe { &*param };
    // CGL offers 4.1 core at most; virglrenderer tries newer versions first and steps down.
    if p.compat_ctx != 0 || p.major_ver > 4 || (p.major_ver == 4 && p.minor_ver > 1) {
        return std::ptr::null_mut();
    }
    let mut gl = GL.lock().unwrap();
    if gl.pix == 0 {
        let attribs = [
            KCGLPFA_OPENGL_PROFILE,
            KCGL_OGLP_VERSION_GL4_CORE,
            KCGLPFA_ACCELERATED,
            KCGLPFA_ALLOW_OFFLINE_RENDERERS,
            0,
        ];
        let mut pix: *mut c_void = std::ptr::null_mut();
        let mut n: c_int = 0;
        if unsafe { CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut n) } != 0 || pix.is_null() {
            return std::ptr::null_mut();
        }
        gl.pix = pix as usize;
    }
    if gl.first == 0 {
        let mut root: *mut c_void = std::ptr::null_mut();
        if unsafe { CGLCreateContext(gl.pix as *mut c_void, std::ptr::null_mut(), &mut root) } != 0 {
            return std::ptr::null_mut();
        }
        gl.first = root as usize;
    }
    // Shared or not, every context joins the root's group: virglrenderer only relies on
    // sharing where it asks for it, and the presenter needs to see every texture.
    let _ = p.shared;
    let mut ctx: *mut c_void = std::ptr::null_mut();
    if unsafe { CGLCreateContext(gl.pix as *mut c_void, gl.first as *mut c_void, &mut ctx) } != 0 {
        return std::ptr::null_mut();
    }
    ctx
}

extern "C" fn destroy_gl_context(_cookie: *mut c_void, ctx: *mut c_void) {
    let mut gl = GL.lock().unwrap();
    if gl.current == ctx as usize {
        gl.current = 0;
    }
    // A destroyed context must not stay current: CGLGetCurrentContext would keep returning it.
    unsafe {
        if CGLGetCurrentContext() == ctx {
            CGLSetCurrentContext(std::ptr::null_mut());
        }
        CGLDestroyContext(ctx)
    };
}

extern "C" fn make_current(_cookie: *mut c_void, _scanout: c_int, ctx: *mut c_void) -> c_int {
    GL.lock().unwrap().current = ctx as usize;
    if switch_context(ctx) == 0 { 0 } else { -22 }
}

/// Makes `ctx` current, flushing the context it replaces. On macOS a context's commands are not
/// seen by the others in its share group until it flushes (Linux drivers flush on every
/// switch), so without this one guest context, or the presenter, reads a texture before another
/// finished drawing it: KWin's blur copied stale or empty pictures and the panel flickered.
fn switch_context(ctx: *mut c_void) -> c_int {
    unsafe {
        let old = CGLGetCurrentContext();
        if !old.is_null() && old != ctx {
            glFlush();
        }
        CGLSetCurrentContext(ctx)
    }
}

/// Makes current, on this thread, the context virglrenderer last asked for.
fn restore_current() {
    let ctx = GL.lock().unwrap().current;
    switch_context(ctx as *mut c_void);
}

// --- Showing the scanout ---------------------------------------------------------------------

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceIsInUse(s: *const c_void) -> u8;
}

/// IOSurfaces a picture is copied into, used in turn so the one on screen is not written.
#[derive(Default)]
struct Targets {
    size: (u32, u32),
    surfaces: Vec<(crate::apps::Surface, u32)>,
    back: usize,
}

impl Targets {
    /// The next surface, (re)made at `size` with `count` surfaces; its GL texture alongside.
    fn next(&mut self, ctx: usize, size: (u32, u32), count: usize) -> Option<(crate::apps::Surface, u32)> {
        if self.size != size {
            self.free();
            // Until all surfaces exist no size is valid, so a failure retries on the next frame.
            for _ in 0..count {
                let surface = crate::apps::new_surface(size.0 as usize, size.1 as usize)?;
                let mut t = 0u32;
                unsafe {
                    glGenTextures(1, &mut t);
                    glBindTexture(GL_TEXTURE_RECTANGLE, t);
                    let ptr = crate::apps::surface_ptr(&surface);
                    if CGLTexImageIOSurface2D(
                        ctx as *mut c_void,
                        GL_TEXTURE_RECTANGLE,
                        GL_RGBA,
                        size.0 as i32,
                        size.1 as i32,
                        GL_BGRA,
                        GL_UNSIGNED_INT_8_8_8_8_REV,
                        ptr,
                        0,
                    ) != 0
                    {
                        glDeleteTextures(1, &t);
                        return None;
                    }
                }
                self.surfaces.push((surface, t));
            }
            self.size = size;
        }
        // Skip a surface the window server still shows while another one is free, so a new
        // picture never lands on the one on screen.
        let n = self.surfaces.len();
        let pick = (0..n)
            .map(|i| (self.back + i) % n)
            .find(|&i| unsafe { IOSurfaceIsInUse(crate::apps::surface_ptr(&self.surfaces[i].0)) } == 0)
            .unwrap_or(self.back % n);
        self.back = (pick + 1) % n;
        Some(self.surfaces[pick].clone())
    }

    fn free(&mut self) {
        for (_, t) in self.surfaces.drain(..) {
            unsafe { glDeleteTextures(1, &t) };
        }
        self.size = (0, 0);
        self.back = 0;
    }
}

/// Copies guest textures into IOSurfaces, on the GPU, with its own GL context in
/// virglrenderer's share group: the display's scanout, and in Apps mode each window's buffer.
struct Presenter {
    ctx: usize,
    fbos: [u32; 2],
    scanout: Targets,
    /// Apps mode windows by (connection, window id).
    windows: HashMap<(u64, u32), Targets>,
}

impl Presenter {
    fn new() -> Option<Presenter> {
        let (pix, first) = {
            let gl = GL.lock().unwrap();
            (gl.pix, gl.first)
        };
        if pix == 0 || first == 0 {
            return None;
        }
        let mut ctx: *mut c_void = std::ptr::null_mut();
        if unsafe { CGLCreateContext(pix as *mut c_void, first as *mut c_void, &mut ctx) } != 0 {
            return None;
        }
        let mut fbos = [0u32; 2];
        unsafe {
            switch_context(ctx);
            glGenFramebuffers(2, fbos.as_mut_ptr());
        }
        Some(Presenter { ctx: ctx as usize, fbos, scanout: Targets::default(), windows: HashMap::new() })
    }

    /// Copies texture `tex` (w x h) into the next scanout surface and returns it. `flip` turns
    /// it upside down on the way.
    fn copy(&mut self, tex: u32, w: u32, h: u32, flip: bool) -> Option<crate::apps::Surface> {
        switch_context(self.ctx as *mut c_void);
        let (surface, target) = self.scanout.next(self.ctx, (w, h), 2)?;
        self.blit(tex, h, (0, 0, w as i32, h as i32), target, flip, false);
        Some(surface)
    }

    /// Copies the `crop` rectangle (x, y, w, h; picture coordinates, top-down) of texture `tex`
    /// (`th` rows) into the next surface of an Apps mode window. Three surfaces: one on screen,
    /// one waiting to be shown, one being written.
    fn copy_window(&mut self, key: (u64, u32), tex: u32, th: u32, crop: (i32, i32, i32, i32), flip: bool, opaque: bool) -> Option<crate::apps::Surface> {
        switch_context(self.ctx as *mut c_void);
        let ctx = self.ctx;
        let (surface, target) = self.windows.entry(key).or_default().next(ctx, (crop.2 as u32, crop.3 as u32), 3)?;
        self.blit(tex, th, crop, target, flip, opaque);
        Some(surface)
    }

    fn forget(&mut self, keep: impl Fn(&(u64, u32)) -> bool) {
        switch_context(self.ctx as *mut c_void);
        self.windows.retain(|k, t| {
            let k = keep(k);
            if !k {
                t.free();
            }
            k
        });
    }

    /// Blits `crop` of `tex` into `target` (a rectangle texture of crop's size). Without `flip`
    /// texture row r is picture row r; with it, picture row r is texture row th - 1 - r.
    /// `opaque`: the alpha channel is undefined (an X8 format), so it is set to one.
    fn blit(&self, tex: u32, th: u32, crop: (i32, i32, i32, i32), target: u32, flip: bool, opaque: bool) {
        let (x, y, w, h) = crop;
        unsafe {
            glBindFramebuffer(GL_READ_FRAMEBUFFER, self.fbos[0]);
            glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            glBindFramebuffer(GL_DRAW_FRAMEBUFFER, self.fbos[1]);
            glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, target, 0);
            if flip {
                let top = th as i32 - y;
                glBlitFramebuffer(x, top - h, x + w, top, 0, h, w, 0, GL_COLOR_BUFFER_BIT, GL_NEAREST);
            } else {
                glBlitFramebuffer(x, y, x + w, y + h, 0, 0, w, h, GL_COLOR_BUFFER_BIT, GL_NEAREST);
            }
            if opaque {
                glColorMask(0, 0, 0, 1);
                glClearColor(0.0, 0.0, 0.0, 1.0);
                glClear(GL_COLOR_BUFFER_BIT);
                glColorMask(1, 1, 1, 1);
            }
            glBindFramebuffer(GL_READ_FRAMEBUFFER, 0);
            glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
            glFlush();
        }
    }
}

// --- Fences ----------------------------------------------------------------------------------

/// A fence virglrenderer reported as signalled, waiting for the queue to answer its commands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Signal {
    Global(u32),
    Context { ctx: u32, ring: u32, id: u64 },
}
static SIGNALLED: Mutex<Vec<Signal>> = Mutex::new(Vec::new());

extern "C" fn write_fence(_cookie: *mut c_void, fence: u32) {
    SIGNALLED.lock().unwrap().push(Signal::Global(fence));
}

extern "C" fn write_context_fence(_cookie: *mut c_void, ctx: u32, ring: u32, id: u64) {
    SIGNALLED.lock().unwrap().push(Signal::Context { ctx, ring, id });
}

/// A fenced command whose answer waits for its fence.
pub struct Pending<E> {
    pub element: E,
    pub response: Vec<u8>,
    fence: u64,
    ctx: u32,
    ring: Option<u32>,
    pub since: std::time::Instant,
}

impl<E> Pending<E> {
    pub fn new(element: E, response: Vec<u8>, fence: u64, ctx: u32, ring: Option<u32>) -> Self {
        Pending { element, response, fence, ctx, ring, since: std::time::Instant::now() }
    }
}

/// Device counters for `appstats`: commands, their time on the device queue (µs), display
/// flushes, fences answered, fence wait (µs) and the longest wait (µs).
pub static STATS: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];

pub fn stat(i: usize, v: u64) {
    STATS[i].fetch_add(v, std::sync::atomic::Ordering::Relaxed);
}

/// The GPU line of `appstats` over `secs` seconds; resets the counters.
pub fn stats_text(secs: f64) -> String {
    let [cmds, busy, flushes, fences, wait, max] = std::array::from_fn(|i| STATS[i].swap(0, std::sync::atomic::Ordering::Relaxed));
    format!(
        "gpu: {:.0} commands/s, queue busy {:.0}%, {:.1} display flushes/s, {:.0} fences/s waiting {:.2} ms on average, {:.1} ms at most\n",
        cmds as f64 / secs,
        busy as f64 / secs / 1e4,
        flushes as f64 / secs,
        fences as f64 / secs,
        if fences > 0 { wait as f64 / fences as f64 / 1000.0 } else { 0.0 },
        max as f64 / 1000.0
    )
}

/// Removes and returns the waiting commands a signal completes (fences signal in order, so a
/// signal completes every earlier fence on the same timeline too).
pub fn complete<E>(pending: &mut Vec<Pending<E>>, sig: Signal) -> Vec<Pending<E>> {
    let mut done = Vec::new();
    let mut i = 0;
    while i < pending.len() {
        let p = &pending[i];
        let hit = match sig {
            // Global fences carry the low 32 bits of the guest's fence id.
            Signal::Global(f) => p.ring.is_none() && (p.fence as u32) <= f,
            Signal::Context { ctx, ring, id } => p.ring == Some(ring) && p.ctx == ctx && p.fence <= id,
        };
        if hit { done.push(pending.remove(i)) } else { i += 1 }
    }
    done
}

// --- The renderer ----------------------------------------------------------------------------

/// Guest memory behind a resource: the framework's mappings (kept alive while attached) and the
/// iovec list virglrenderer holds a pointer to.
struct Backing {
    _maps: Vec<Retained<NSObject>>,
    // virglrenderer keeps a pointer to this list while the backing is attached.
    _iov: Box<[IoVec]>,
}

pub struct Renderer {
    lib: Lib,
    backing: HashMap<u32, Backing>,
    resources: Vec<u32>,
    contexts: Vec<u32>,
    pub info: String,
    /// The size the guest is offered for its one display, in pixels.
    pub display: (u32, u32),
    /// The refresh rate the display reports in its EDID, in Hz (see [`edid`]).
    pub refresh: u32,
    /// The resource the guest shows on the display, if any.
    scanout: Option<u32>,
    /// Nobody sees the display (Apps mode): flushes copy nothing.
    pub hide_scanout: bool,
    presenter: Option<Presenter>,
}
// Used only on the device's serial queue (and behind RENDERER's lock).
unsafe impl Send for Renderer {}

static RENDERER: Mutex<Option<Renderer>> = Mutex::new(None);

/// What the queue does with one control command.
pub enum Reply {
    Now(Vec<u8>),
    Fenced { response: Vec<u8>, fence: u64, ctx: u32, ring: Option<u32> },
}

/// A command's answer plus, after a flush of the scanout, the frame to show.
pub struct Outcome {
    pub reply: Reply,
    pub frame: Option<crate::apps::Surface>,
}

/// Loads virglrenderer and initialises it with Apple OpenGL. One VM per process.
pub fn start() -> Result<String, String> {
    let mut slot = RENDERER.lock().unwrap();
    if slot.is_some() {
        return Err("another VM in this deskvm already uses gpu=virgl".into());
    }
    let lib = Lib::load()?;
    // virglrenderer keeps the pointer: the callbacks must outlive it.
    let cbs: &'static mut Callbacks = Box::leak(Box::new(Callbacks {
        version: 4,
        write_fence: Some(write_fence),
        create_gl_context: Some(create_gl_context),
        destroy_gl_context: Some(destroy_gl_context),
        make_current: Some(make_current),
        get_drm_fd: None,
        write_context_fence: Some(write_context_fence),
        get_server_fd: None,
        get_egl_display: None,
    }));
    // The cookie only has to be non-null: the callbacks use statics.
    static COOKIE: u8 = 0;
    let rc = unsafe { (lib.init)((&COOKIE as *const u8).cast_mut().cast(), 0, cbs) };
    if rc != 0 {
        return Err(format!("virgl_renderer_init failed ({rc})"));
    }
    let mut r = Renderer {
        lib,
        backing: HashMap::new(),
        resources: Vec::new(),
        contexts: Vec::new(),
        info: String::new(),
        display: (1280, 800),
        refresh: 60,
        scanout: None,
        hide_scanout: false,
        presenter: None,
    };
    restore_current();
    let caps = r.capsets();
    r.info = format!(
        "virgl ready: {}; capsets {}",
        r.renderer_name().unwrap_or_else(|| "unknown renderer".into()),
        caps.iter().map(|(id, v, s)| format!("{id} v{v} {s}B")).collect::<Vec<_>>().join(", ")
    );
    let info = r.info.clone();
    // Whichever thread started it, later calls run on the device queue (see `with`).
    unsafe { CGLSetCurrentContext(std::ptr::null_mut()) };
    *slot = Some(r);
    Ok(info)
}

/// Runs `f` on the renderer, with its GL context current on this thread. Afterwards the work is
/// flushed and no context is left current: the device queue runs on whichever worker thread is
/// free, and a context left current on one thread could be destroyed from another, leaving the
/// first with a dangling current context that the next switch would flush.
pub fn with<T>(f: impl FnOnce(&mut Renderer) -> T) -> Option<T> {
    let mut slot = RENDERER.lock().unwrap();
    let r = slot.as_mut()?;
    restore_current();
    let out = f(r);
    unsafe {
        if !CGLGetCurrentContext().is_null() {
            glFlush();
            CGLSetCurrentContext(std::ptr::null_mut());
        }
    }
    Some(out)
}

/// Runs `f` on the renderer's bookkeeping, without touching GL (any thread).
pub fn with_state<T>(f: impl FnOnce(&mut Renderer) -> T) -> Option<T> {
    RENDERER.lock().unwrap().as_mut().map(f)
}

/// Apps mode: copies window `key`'s picture, the `crop` (x, y, w, h, pixels from the top-left)
/// of guest resource `res`, into an IOSurface for its Mac window. On the GPU: the guest only
/// names the buffer KWin rendered the window into.
pub fn present_window(key: (u64, u32), res: u32, crop: (i32, i32, i32, i32), opaque: bool) -> Option<crate::apps::Surface> {
    with(|r| r.present_window(key, res, crop, opaque)).flatten()
}

/// Frees the copies of the windows `keep` says no to.
pub fn forget_windows(keep: impl Fn(&(u64, u32)) -> bool) {
    with(|r| {
        if let Some(p) = r.presenter.as_mut() {
            p.forget(keep);
        }
    });
}

/// Polls fences and returns what signalled since the last call.
pub fn poll() -> Vec<Signal> {
    with(|r| unsafe { (r.lib.poll)() });
    std::mem::take(&mut *SIGNALLED.lock().unwrap())
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()))
}

fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    b.get(off..off + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()))
}

/// `RESP_OK_DISPLAY_INFO`: scanout 0 enabled at `size`, the others off.
fn display_info(req: &[u8], size: (u32, u32)) -> Vec<u8> {
    let mut r = header(req, RESP_OK_DISPLAY_INFO);
    for i in 0..MAX_SCANOUTS {
        // struct virtio_gpu_display_one: rect (x, y, w, h), enabled, flags.
        let (w, h, on) = if i == 0 { (size.0, size.1, 1) } else { (0, 0, 0) };
        for v in [0, 0, w, h, on, 0] {
            r.extend_from_slice(&v.to_le_bytes());
        }
    }
    r
}

/// The EDID of a display of `size` refreshing at `hz`: an EDID 1.4 base block that names the
/// display, and a DisplayID extension with its one timing. The guest compositor paces its
/// output and its window captures (Apps mode) by this rate, so deskvm sets it to the fastest
/// Mac screen's. The base block's own timing descriptor tops out at a 655 MHz pixel clock,
/// below a Retina-sized display at 120 Hz, so its first descriptor is the name instead.
///
/// Outside 64..=8192 pixels there is no EDID: the guest then makes its own modes from the
/// display info, at 60 Hz. An EDID clamped to a different size would leave it no mode at all,
/// as it drops a preferred mode that does not match the display info.
pub fn edid(size: (u32, u32), hz: u32) -> Vec<u8> {
    if !(64..=8192).contains(&size.0) || !(64..=8192).contains(&size.1) {
        return Vec::new();
    }
    let (w, h) = size;
    let hz = hz.clamp(24, 240);
    let mut base = [0u8; 128];
    base[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
    // Manufacturer "DVM" (three 5-bit letters) and product 1. KWin keeps an output's settings
    // by these, so they stay the same at every size.
    let letter = |c: u8| u16::from(c - b'A' + 1);
    base[8..10].copy_from_slice(&((letter(b'D') << 10) | (letter(b'V') << 5) | letter(b'M')).to_be_bytes());
    base[10] = 1;
    base[17] = 35; // model year 2025
    base[18] = 1;
    base[19] = 4; // EDID 1.4
    base[20] = 0xa5; // digital, 8 bits per colour, DisplayPort
    base[23] = 120; // gamma 2.2
    base[24] = 0x04; // RGB 4:4:4, sRGB is the default colour space
    // sRGB primaries and D65 white as 10-bit fractions: red, green, blue, white (x, y).
    let c: [u16; 8] = [655, 338, 307, 614, 154, 61, 320, 337];
    let low = |i: usize| (c[i] & 3) as u8;
    base[25] = (low(0) << 6) | (low(1) << 4) | (low(2) << 2) | low(3);
    base[26] = (low(4) << 6) | (low(5) << 4) | (low(6) << 2) | low(7);
    for (i, v) in c.iter().enumerate() {
        base[27 + i] = (v >> 2) as u8;
    }
    base[38..54].fill(1); // no standard timings
    // Four display descriptors: the name, then three dummies.
    for (i, d) in base[54..126].chunks_exact_mut(18).enumerate() {
        d[3] = if i == 0 { 0xfc } else { 0x10 };
        if i == 0 {
            d[5..18].copy_from_slice(b"DeskVM\n      ");
        }
    }
    base[126] = 1; // one extension
    base[127] = checksum(&base[..127]);

    // DisplayID 1.3 section: one Type I detailed timing data block.
    let (hfront, hsync, hblank) = (48u32, 32u32, 160u32);
    let (vfront, vsync, vblank) = (3u32, 6u32, 60u32);
    let total = u64::from(w + hblank) * u64::from(h + vblank);
    // The pixel clock in 10 kHz units, rounded up so the rate is at least `hz`: KWin caps
    // window captures at the whole hertz below it.
    let clock = (total * u64::from(hz)).div_ceil(10_000) as u32;
    let mut t = Vec::with_capacity(20);
    t.extend_from_slice(&(clock - 1).to_le_bytes()[..3]);
    t.push(0x88); // preferred, aspect ratio undefined
    // Each field is stored minus one; bit 15 of the sync offsets marks positive polarity.
    for v in [w, hblank, hfront | 0x8000, hsync, h, vblank, vfront, vsync] {
        t.extend_from_slice(&(v as u16 - 1).to_le_bytes());
    }
    let mut ext = [0u8; 128];
    ext[0] = 0x70; // DisplayID extension
    let section = [0x13, 3 + 20, 0, 0, 0x03, 0, 20];
    ext[1..8].copy_from_slice(&section);
    ext[8..28].copy_from_slice(&t);
    ext[28] = checksum(&ext[1..28]);
    ext[127] = checksum(&ext[..127]);
    [base, ext].concat()
}

/// The byte that makes `b` plus itself sum to zero, as EDID blocks and DisplayID sections need.
fn checksum(b: &[u8]) -> u8 {
    0u8.wrapping_sub(b.iter().fold(0u8, |a, &x| a.wrapping_add(x)))
}

/// `RESP_OK_EDID` for scanout 0 at `size` and `hz`; other scanouts have no display.
fn edid_response(req: &[u8], scanout: u32, size: (u32, u32), hz: u32) -> Result<Vec<u8>, u32> {
    if scanout != 0 {
        return Err(RESP_ERR_INVALID_PARAMETER);
    }
    let data = edid(size, hz);
    let mut r = header(req, RESP_OK_EDID);
    r.extend_from_slice(&(data.len() as u32).to_le_bytes());
    r.extend_from_slice(&0u32.to_le_bytes());
    r.extend_from_slice(&data);
    r.resize(HDR_LEN + 8 + 1024, 0);
    Ok(r)
}

/// A response header echoing the request's fence and context.
pub fn header(req: &[u8], kind: u32) -> Vec<u8> {
    let flags = u32_at(req, 4).unwrap_or(0) & (FLAG_FENCE | FLAG_INFO_RING_IDX);
    let mut r = Vec::with_capacity(HDR_LEN);
    r.extend_from_slice(&kind.to_le_bytes());
    r.extend_from_slice(&flags.to_le_bytes());
    r.extend_from_slice(&req[8..24]);
    r
}

impl Renderer {
    /// (capset id, max version, max size) for each capset virglrenderer supports.
    fn capsets(&self) -> Vec<(u32, u32, u32)> {
        CAPSETS
            .iter()
            .map(|&id| {
                let (mut v, mut s) = (0u32, 0u32);
                unsafe { (self.lib.get_cap_set)(id, &mut v, &mut s) };
                (id, v, s)
            })
            .collect()
    }

    /// The host renderer name virglrenderer reports to the guest (in the VIRGL2 caps).
    fn renderer_name(&self) -> Option<String> {
        let (_, v, s) = *self.capsets().iter().find(|c| c.0 == 2)?;
        if s == 0 {
            return None;
        }
        let mut buf = vec![0u8; s as usize];
        unsafe { (self.lib.fill_caps)(2, v, buf.as_mut_ptr().cast()) };
        // `struct virgl_caps_v2`: the renderer string is a 64-byte field; find it by content.
        let text = String::from_utf8_lossy(&buf);
        text.split('\0').find(|s| s.len() > 6 && s.chars().all(|c| c.is_ascii_graphic() || c == ' ')).map(str::to_string)
    }

    pub fn num_capsets(&self) -> u32 {
        CAPSETS.len() as u32
    }

    /// Forgets every context and resource (the guest driver reset the device).
    pub fn reset(&mut self) {
        for ctx in std::mem::take(&mut self.contexts) {
            unsafe { (self.lib.context_destroy)(ctx) };
        }
        for res in std::mem::take(&mut self.resources) {
            self.detach(res);
            unsafe { (self.lib.resource_unref)(res) };
        }
        self.backing.clear();
        self.scanout = None;
        unsafe { (self.lib.reset)() };
        SIGNALLED.lock().unwrap().clear();
    }

    fn detach(&mut self, res: u32) {
        // Detach first: virglrenderer copies host-memory buffers out of the iovecs on detach,
        // so the mappings must outlive the call.
        if let Some(backing) = self.backing.remove(&res) {
            let mut iov: *mut IoVec = std::ptr::null_mut();
            let mut n: c_int = 0;
            unsafe { (self.lib.resource_detach_iov)(res as c_int, &mut iov, &mut n) };
            drop(backing);
        }
    }

    /// Handles one control command. `map` turns a guest physical range into host memory.
    pub fn handle(&mut self, req: &[u8], map: &dyn Fn(u64, usize) -> Option<(Retained<NSObject>, *mut c_void)>) -> Outcome {
        let mut frame = None;
        let reply = self.reply(req, map, &mut frame);
        Outcome { reply, frame }
    }

    fn reply(
        &mut self,
        req: &[u8],
        map: &dyn Fn(u64, usize) -> Option<(Retained<NSObject>, *mut c_void)>,
        frame: &mut Option<crate::apps::Surface>,
    ) -> Reply {
        let kind = u32_at(req, 0).unwrap_or(0);
        let flags = u32_at(req, 4).unwrap_or(0);
        let fence = u64_at(req, 8).unwrap_or(0);
        let ctx = u32_at(req, 16).unwrap_or(0);
        let ring = u32_at(req, 20).unwrap_or(0) & 0xff;
        let body = &req[HDR_LEN.min(req.len())..];
        let response = match self.command(kind, ctx, req, body, map, frame) {
            Ok(resp) => resp,
            Err(code) => header(req, code),
        };
        if flags & FLAG_FENCE == 0 {
            return Reply::Now(response);
        }
        // An answer to a fenced command waits until the work submitted so far has finished.
        let (rc, ring) = if flags & FLAG_INFO_RING_IDX != 0 {
            (unsafe { (self.lib.context_create_fence)(ctx, 0, ring, fence) }, Some(ring))
        } else {
            (unsafe { (self.lib.create_fence)(fence as u32 as c_int, ctx) }, None)
        };
        if rc != 0 {
            eprintln!("deskvm gpu: fence {fence} not created ({rc})");
            return Reply::Now(response);
        }
        Reply::Fenced { response, fence, ctx, ring }
    }

    fn command(
        &mut self,
        kind: u32,
        ctx: u32,
        req: &[u8],
        b: &[u8],
        map: &dyn Fn(u64, usize) -> Option<(Retained<NSObject>, *mut c_void)>,
        frame: &mut Option<crate::apps::Surface>,
    ) -> Result<Vec<u8>, u32> {
        let ok = || header(req, RESP_OK_NODATA);
        let need = |n: usize| if b.len() >= n { Ok(()) } else { Err(RESP_ERR_INVALID_PARAMETER) };
        let w = |i: usize| u32_at(b, i * 4).unwrap_or(0);
        match kind {
            CMD_GET_DISPLAY_INFO => Ok(display_info(req, self.display)),
            CMD_GET_EDID => {
                need(4)?;
                edid_response(req, w(0), self.display, self.refresh)
            }
            CMD_GET_CAPSET_INFO => {
                need(4)?;
                let index = w(0) as usize;
                let (id, v, s) = *self.capsets().get(index).ok_or(RESP_ERR_INVALID_PARAMETER)?;
                let mut r = header(req, RESP_OK_CAPSET_INFO);
                for x in [id, v, s, 0] {
                    r.extend_from_slice(&x.to_le_bytes());
                }
                Ok(r)
            }
            CMD_GET_CAPSET => {
                need(8)?;
                let (id, version) = (w(0), w(1));
                let (_, max_v, size) = *self.capsets().iter().find(|c| c.0 == id).ok_or(RESP_ERR_INVALID_PARAMETER)?;
                if version > max_v || size == 0 {
                    return Err(RESP_ERR_INVALID_PARAMETER);
                }
                let mut caps = vec![0u8; size as usize];
                unsafe { (self.lib.fill_caps)(id, version, caps.as_mut_ptr().cast()) };
                let mut r = header(req, RESP_OK_CAPSET);
                r.extend_from_slice(&caps);
                Ok(r)
            }
            CMD_RESOURCE_CREATE_2D => {
                need(16)?;
                let mut a = ResourceCreateArgs {
                    handle: w(0),
                    target: 2, // PIPE_TEXTURE_2D
                    format: w(1),
                    bind: 1 << 1, // render target
                    width: w(2),
                    height: w(3),
                    depth: 1,
                    array_size: 1,
                    flags: 1 << 0, // VIRTIO_GPU_RESOURCE_FLAG_Y_0_TOP
                    ..Default::default()
                };
                self.create(&mut a)?;
                Ok(ok())
            }
            CMD_RESOURCE_CREATE_3D => {
                need(48)?;
                let mut a = ResourceCreateArgs {
                    handle: w(0),
                    target: w(1),
                    format: w(2),
                    bind: w(3),
                    width: w(4),
                    height: w(5),
                    depth: w(6),
                    array_size: w(7),
                    last_level: w(8),
                    nr_samples: w(9),
                    flags: w(10),
                };
                self.create(&mut a)?;
                Ok(ok())
            }
            CMD_RESOURCE_UNREF => {
                need(4)?;
                let res = w(0);
                let i = self.resources.iter().position(|&r| r == res).ok_or(RESP_ERR_INVALID_RESOURCE_ID)?;
                self.resources.swap_remove(i);
                self.detach(res);
                unsafe { (self.lib.resource_unref)(res) };
                Ok(ok())
            }
            CMD_RESOURCE_ATTACH_BACKING => {
                need(8)?;
                let (res, n) = (w(0), w(1));
                if !self.resources.contains(&res) {
                    return Err(RESP_ERR_INVALID_RESOURCE_ID);
                }
                if n == 0 || n > MAX_BACKING_ENTRIES {
                    return Err(RESP_ERR_INVALID_PARAMETER);
                }
                need(8 + n as usize * 16)?;
                let mut maps = Vec::with_capacity(n as usize);
                let mut iov = Vec::with_capacity(n as usize);
                for i in 0..n as usize {
                    let e = 8 + i * 16;
                    let addr = u64_at(b, e).unwrap();
                    let len = u32_at(b, e + 8).unwrap() as usize;
                    let (m, ptr) = map(addr, len).ok_or(RESP_ERR_UNSPEC)?;
                    maps.push(m);
                    iov.push(IoVec { base: ptr, len });
                }
                self.detach(res);
                let mut iov = iov.into_boxed_slice();
                let rc = unsafe { (self.lib.resource_attach_iov)(res as c_int, iov.as_mut_ptr(), iov.len() as c_int) };
                if rc != 0 {
                    return Err(RESP_ERR_UNSPEC);
                }
                self.backing.insert(res, Backing { _maps: maps, _iov: iov });
                Ok(ok())
            }
            CMD_RESOURCE_DETACH_BACKING => {
                need(4)?;
                self.detach(w(0));
                Ok(ok())
            }
            CMD_TRANSFER_TO_HOST_2D => {
                // rect x, y, w, h; offset (u64); resource id.
                need(28)?;
                let mut bx = VirglBox { x: w(0), y: w(1), z: 0, w: w(2), h: w(3), d: 1 };
                let offset = u64_at(b, 16).unwrap();
                let res = w(6);
                let rc = unsafe { (self.lib.transfer_write_iov)(res, 0, 0, 0, 0, &mut bx, offset, std::ptr::null_mut(), 0) };
                if rc != 0 { Err(RESP_ERR_INVALID_RESOURCE_ID) } else { Ok(ok()) }
            }
            CMD_TRANSFER_TO_HOST_3D | CMD_TRANSFER_FROM_HOST_3D => {
                // box (6 x u32), offset (u64), resource id, level, stride, layer stride.
                need(48)?;
                let mut bx = VirglBox { x: w(0), y: w(1), z: w(2), w: w(3), h: w(4), d: w(5) };
                let offset = u64_at(b, 24).unwrap();
                let (res, level, stride, layer_stride) = (w(8), w(9), w(10), w(11));
                let rc = unsafe {
                    if kind == CMD_TRANSFER_TO_HOST_3D {
                        (self.lib.transfer_write_iov)(res, ctx, level as c_int, stride, layer_stride, &mut bx, offset, std::ptr::null_mut(), 0)
                    } else {
                        (self.lib.transfer_read_iov)(res, ctx, level, stride, layer_stride, &mut bx, offset, std::ptr::null_mut(), 0)
                    }
                };
                if rc != 0 { Err(RESP_ERR_INVALID_PARAMETER) } else { Ok(ok()) }
            }
            CMD_CTX_CREATE => {
                // nlen, context_init, debug_name[64].
                need(8)?;
                let (nlen, init) = (w(0).min(64), w(1));
                let name: Vec<u8> = b.get(8..8 + nlen as usize).map(|s| s.to_vec()).unwrap_or_default();
                let rc = unsafe {
                    if init & 0xff != 0 {
                        (self.lib.context_create_with_flags)(ctx, init & 0xff, name.len() as u32, name.as_ptr().cast())
                    } else {
                        (self.lib.context_create)(ctx, name.len() as u32, name.as_ptr().cast())
                    }
                };
                if rc != 0 {
                    return Err(RESP_ERR_UNSPEC);
                }
                self.contexts.push(ctx);
                Ok(ok())
            }
            CMD_CTX_DESTROY => {
                let i = self.contexts.iter().position(|&c| c == ctx).ok_or(RESP_ERR_INVALID_CONTEXT_ID)?;
                self.contexts.swap_remove(i);
                unsafe { (self.lib.context_destroy)(ctx) };
                Ok(ok())
            }
            CMD_CTX_ATTACH_RESOURCE | CMD_CTX_DETACH_RESOURCE => {
                need(4)?;
                unsafe {
                    if kind == CMD_CTX_ATTACH_RESOURCE {
                        (self.lib.ctx_attach_resource)(ctx as c_int, w(0) as c_int)
                    } else {
                        (self.lib.ctx_detach_resource)(ctx as c_int, w(0) as c_int)
                    }
                };
                Ok(ok())
            }
            CMD_SUBMIT_3D => {
                need(8)?;
                let size = w(0) as usize;
                need(8 + size)?;
                // virglrenderer wants a 4-byte aligned buffer.
                let mut words = vec![0u32; size.div_ceil(4)];
                unsafe { std::ptr::copy_nonoverlapping(b[8..8 + size].as_ptr(), words.as_mut_ptr().cast::<u8>(), size) };
                let rc = unsafe { (self.lib.submit_cmd)(words.as_mut_ptr().cast(), ctx as c_int, (size / 4) as c_int) };
                if rc != 0 { Err(RESP_ERR_INVALID_PARAMETER) } else { Ok(ok()) }
            }
            CMD_SET_SCANOUT => {
                // rect x, y, w, h; scanout id; resource id.
                need(24)?;
                if w(4) != 0 {
                    return Err(0x1202); // ERR_INVALID_SCANOUT_ID
                }
                let res = w(5);
                if res != 0 && !self.resources.contains(&res) {
                    return Err(RESP_ERR_INVALID_RESOURCE_ID);
                }
                self.scanout = (res != 0).then_some(res);
                Ok(ok())
            }
            CMD_RESOURCE_FLUSH => {
                // rect x, y, w, h; resource id.
                need(20)?;
                stat(2, 1);
                if self.scanout == Some(w(4)) && !self.hide_scanout {
                    *frame = self.present(w(4));
                }
                Ok(ok())
            }
            _ => Err(RESP_ERR_UNSPEC),
        }
    }

    fn present_window(&mut self, key: (u64, u32), res: u32, crop: (i32, i32, i32, i32), opaque: bool) -> Option<crate::apps::Surface> {
        if !self.resources.contains(&res) {
            return None;
        }
        let mut info = ResourceInfo::default();
        if unsafe { (self.lib.resource_get_info)(res as c_int, &mut info) } != 0 || info.tex_id == 0 {
            return None;
        }
        let (tw, th) = (info.width as i64, info.height as i64);
        let (x, y, w, h) = (crop.0 as i64, crop.1 as i64, crop.2 as i64, crop.3 as i64);
        if w <= 0 || h <= 0 || x < 0 || y < 0 || x + w > tw || y + h > th {
            return None;
        }
        if self.presenter.is_none() {
            self.presenter = Presenter::new();
        }
        let flip = info.flags & 1 != 0;
        self.presenter.as_mut()?.copy_window(key, info.tex_id, info.height, crop, flip, opaque)
    }

    /// The display's current picture, for a window shown again.
    pub fn present_scanout(&mut self) -> Option<crate::apps::Surface> {
        let res = self.scanout?;
        self.present(res)
    }

    /// Copies the scanout resource's picture into a surface for the window.
    fn present(&mut self, res: u32) -> Option<crate::apps::Surface> {
        let mut info = ResourceInfo::default();
        if unsafe { (self.lib.resource_get_info)(res as c_int, &mut info) } != 0 || info.tex_id == 0 {
            return None;
        }
        if self.presenter.is_none() {
            self.presenter = Presenter::new();
        }
        // virglrenderer's Y_0_TOP flag follows GL: without it, the texture's first row is the
        // picture's top (qemu flips only then, because it blits into a bottom-up window). The
        // IOSurface is top-down, so flip exactly when the flag is set.
        let flip = info.flags & 1 != 0;
        let out = self.presenter.as_mut()?.copy(info.tex_id, info.width, info.height, flip);
        restore_current();
        out
    }

    fn create(&mut self, a: &mut ResourceCreateArgs) -> Result<(), u32> {
        if a.handle == 0 || self.resources.contains(&a.handle) {
            return Err(RESP_ERR_INVALID_RESOURCE_ID);
        }
        let rc = unsafe { (self.lib.resource_create)(a, std::ptr::null_mut(), 0) };
        if rc != 0 {
            return Err(RESP_ERR_OUT_OF_MEMORY);
        }
        self.resources.push(a.handle);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(fence: u64, ctx: u32, ring: Option<u32>) -> Pending<u32> {
        Pending { element: fence as u32, response: Vec::new(), fence, ctx, ring, since: std::time::Instant::now() }
    }

    #[test]
    fn a_global_fence_completes_every_earlier_global_fence() {
        let mut pending = vec![p(1, 0, None), p(2, 3, None), p(3, 3, Some(0)), p(5, 0, None)];
        let done: Vec<u32> = complete(&mut pending, Signal::Global(2)).into_iter().map(|d| d.element).collect();
        assert_eq!(done, vec![1, 2]);
        assert_eq!(pending.len(), 2);
    }

    #[test]
    fn a_context_fence_completes_only_its_own_ring() {
        let mut pending = vec![p(1, 3, Some(0)), p(2, 3, Some(1)), p(3, 4, Some(0)), p(4, 3, Some(0))];
        let done: Vec<u32> =
            complete(&mut pending, Signal::Context { ctx: 3, ring: 0, id: 4 }).into_iter().map(|d| d.element).collect();
        assert_eq!(done, vec![1, 4]);
        assert_eq!(pending.len(), 2);
    }

    #[test]
    fn display_info_offers_one_display() {
        let req = vec![0u8; 24];
        let r = display_info(&req, (3024, 1606));
        assert_eq!(r.len(), HDR_LEN + MAX_SCANOUTS * 24);
        assert_eq!(u32_at(&r, 0), Some(RESP_OK_DISPLAY_INFO));
        assert_eq!((u32_at(&r, 32), u32_at(&r, 36), u32_at(&r, 40)), (Some(3024), Some(1606), Some(1)));
        assert_eq!(u32_at(&r, HDR_LEN + 24 + 16), Some(0));
    }

    /// The refresh rate KWin computes from an EDID's DisplayID timing, in mHz.
    fn edid_refresh_mhz(e: &[u8]) -> u64 {
        let t = &e[136..156];
        let f = |i: usize| u64::from(u16::from_le_bytes([t[i], t[i + 1]]) & 0x7fff) + 1;
        let clock_khz = (u64::from(u32::from_le_bytes([t[0], t[1], t[2], 0])) + 1) * 10;
        let (htotal, vtotal) = (f(4) + f(6), f(12) + f(14));
        (clock_khz * 1_000_000 / htotal + vtotal / 2) / vtotal
    }

    #[test]
    fn edid_follows_the_requested_refresh() {
        for (size, hz) in [((1512, 982), 60), ((3024, 1964), 120), ((5120, 2880), 144), ((64, 64), 240)] {
            // KWin takes the whole hertz of the mHz rate, so this must be exactly `hz`.
            let mhz = edid_refresh_mhz(&edid(size, hz));
            assert_eq!(mhz / 1000, u64::from(hz), "{size:?}: {mhz} mHz");
        }
    }

    #[test]
    fn edid_reports_the_display_at_120_hz() {
        let e = edid((3024, 1964), 120);
        assert_eq!(e.len(), 256);
        for block in e.chunks_exact(128) {
            assert_eq!(block.iter().fold(0u8, |a, &x| a.wrapping_add(x)), 0, "block checksum");
        }
        assert_eq!(&e[..8], &[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        // DisplayID section: header, one 20-byte block, checksum.
        let s = &e[129..157];
        assert_eq!(s.iter().fold(0u8, |a, &x| a.wrapping_add(x)), 0, "section checksum");
        assert_eq!((s[0], s[1], s[4], s[6]), (0x13, 23, 0x03, 20));
        let t = &s[7..27];
        let f = |i: usize| u16::from_le_bytes([t[i], t[i + 1]]) + 1;
        assert_eq!(t[3], 0x88, "preferred, aspect ratio undefined");
        assert_eq!((f(4), f(12)), (3024, 1964));
        // KWin caps window captures at the refresh rate's whole hertz.
        let mhz = edid_refresh_mhz(&e);
        assert!((120_000..120_100).contains(&mhz), "{mhz}");
    }

    #[test]
    fn edid_response_fills_the_guest_buffer() {
        let mut req = vec![0u8; 32];
        req[0..4].copy_from_slice(&CMD_GET_EDID.to_le_bytes());
        let r = edid_response(&req, 0, (1512, 982), 120).unwrap();
        assert_eq!(r.len(), HDR_LEN + 8 + 1024);
        assert_eq!(u32_at(&r, 0), Some(RESP_OK_EDID));
        assert_eq!(u32_at(&r, HDR_LEN), Some(256));
        assert_eq!(edid_response(&req, 1, (1512, 982), 120), Err(RESP_ERR_INVALID_PARAMETER));
        // Too big for an EDID: size 0, so the guest falls back to modes from the display info.
        let r = edid_response(&req, 0, (10240, 2880), 120).unwrap();
        assert_eq!(r.len(), HDR_LEN + 8 + 1024);
        assert_eq!(u32_at(&r, HDR_LEN), Some(0));
    }

    #[test]
    fn header_echoes_fence_and_context() {
        let mut req = vec![0u8; 24];
        req[0..4].copy_from_slice(&CMD_SUBMIT_3D.to_le_bytes());
        req[4..8].copy_from_slice(&(FLAG_FENCE | 0x40).to_le_bytes());
        req[8..16].copy_from_slice(&9u64.to_le_bytes());
        req[16..20].copy_from_slice(&5u32.to_le_bytes());
        let r = header(&req, RESP_OK_NODATA);
        assert_eq!(u32_at(&r, 0), Some(RESP_OK_NODATA));
        assert_eq!(u32_at(&r, 4), Some(FLAG_FENCE));
        assert_eq!(u64_at(&r, 8), Some(9));
        assert_eq!(u32_at(&r, 16), Some(5));
    }
}
