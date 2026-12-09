//! Play a 48 kHz stereo little-endian PCM stream on the Mac's default output.
use std::ffi::c_void;
use std::io::{self, Read};
use std::ptr::{self, NonNull};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

const BUFFER_COUNT: usize = 3;
const FRAME_BYTES: usize = 4;
const CHUNK: usize = 960 * FRAME_BYTES; // 20 milliseconds

#[repr(C)]
struct AudioFormat {
    sample_rate: f64,
    format: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

// Only the initial fields are needed. Audio Toolbox allocates the full buffer.
#[repr(C)]
struct AudioBuffer {
    capacity: u32,
    data: *mut u8,
    size: u32,
}

type QueueRef = *mut c_void;
type Callback = unsafe extern "C" fn(*mut c_void, QueueRef, *mut AudioBuffer);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(
        format: *const AudioFormat,
        callback: Callback,
        context: *mut c_void,
        run_loop: *const c_void,
        mode: *const c_void,
        flags: u32,
        out: *mut QueueRef,
    ) -> i32;
    fn AudioQueueAllocateBuffer(queue: QueueRef, size: u32, out: *mut *mut AudioBuffer) -> i32;
    fn AudioQueueEnqueueBuffer(
        queue: QueueRef,
        buffer: *mut AudioBuffer,
        descriptions: u32,
        packets: *const c_void,
    ) -> i32;
    fn AudioQueueStart(queue: QueueRef, start_time: *const c_void) -> i32;
    fn AudioQueueDispose(queue: QueueRef, immediate: u8) -> i32;
}

/// The queue returns each completed buffer for reuse. The callback never reads from the guest.
unsafe extern "C" fn recycle(context: *mut c_void, _queue: QueueRef, buffer: *mut AudioBuffer) {
    let sender = unsafe { &*context.cast::<SyncSender<usize>>() };
    let _ = sender.try_send(buffer as usize);
}

fn check(status: i32, operation: &str) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("{operation}: Core Audio error {status}")))
    }
}

struct Queue {
    queue: NonNull<c_void>,
    free: Receiver<usize>,
    // Audio Toolbox can still call `recycle` until the queue has been disposed.
    _sender: Box<SyncSender<usize>>,
}

impl Queue {
    fn new() -> io::Result<Self> {
        let (sender, free) = mpsc::sync_channel(BUFFER_COUNT);
        let mut sender = Box::new(sender);
        let format = AudioFormat {
            sample_rate: 48_000.0,
            format: u32::from_be_bytes(*b"lpcm"),
            flags: (1 << 2) | (1 << 3), // signed integer, packed
            bytes_per_packet: FRAME_BYTES as u32,
            frames_per_packet: 1,
            bytes_per_frame: FRAME_BYTES as u32,
            channels_per_frame: 2,
            bits_per_channel: 16,
            reserved: 0,
        };
        let mut raw = ptr::null_mut();
        check(unsafe {
            AudioQueueNewOutput(&format, recycle, ptr::from_mut(&mut *sender).cast(),
                                ptr::null(), ptr::null(), 0, &mut raw)
        }, "create audio output")?;
        let queue = NonNull::new(raw).ok_or_else(|| io::Error::other("no audio output queue"))?;
        let output = Self { queue, free, _sender: sender };
        for _ in 0..BUFFER_COUNT {
            let mut buffer = ptr::null_mut();
            check(unsafe { AudioQueueAllocateBuffer(raw, CHUNK as u32, &mut buffer) }, "allocate audio buffer")?;
            if buffer.is_null() {
                return Err(io::Error::other("no audio buffer was allocated"));
            }
            output._sender.try_send(buffer as usize)
                .map_err(|_| io::Error::other("could not initialize audio buffers"))?;
        }
        Ok(output)
    }

    fn enqueue(&self, chunk: &[u8]) -> io::Result<()> {
        let buffer = self.free.recv_timeout(Duration::from_secs(2))
            .map_err(|_| io::Error::other("Mac audio output stopped receiving data"))? as *mut AudioBuffer;
        unsafe {
            ptr::copy_nonoverlapping(chunk.as_ptr(), (*buffer).data, chunk.len());
            (*buffer).size = chunk.len() as u32;
            check(AudioQueueEnqueueBuffer(self.queue.as_ptr(), buffer, 0, ptr::null()), "queue audio")
        }
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        unsafe { AudioQueueDispose(self.queue.as_ptr(), 1) };
    }
}

pub(super) fn play(mut pcm: impl Read) -> io::Result<()> {
    let mut chunk = [0; CHUNK];
    // PipeWire only sends frames when a guest application starts playback.
    pcm.read_exact(&mut chunk)?;
    let output = Queue::new()?;
    output.enqueue(&chunk)?;
    check(unsafe { AudioQueueStart(output.queue.as_ptr(), ptr::null()) }, "start audio output")?;
    loop {
        pcm.read_exact(&mut chunk)?;
        output.enqueue(&chunk)?;
    }
}
