//! Play a 48 kHz stereo little-endian PCM stream on the Mac's default output.
use std::ffi::c_void;
use std::io::{self, Read};
use std::ptr::{self, NonNull};
use std::collections::VecDeque;
use std::sync::Mutex;

const BUFFER_COUNT: usize = 3;
const FRAME_BYTES: usize = 4;
const CHUNK: usize = 960 * FRAME_BYTES; // 20 milliseconds
const PREFILL: usize = 3 * CHUNK;
const MAX_QUEUED: usize = 9 * CHUNK;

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

struct Samples {
    pending: VecDeque<u8>,
    playing: bool,
}

impl Samples {
    fn new() -> Self {
        Self { pending: VecDeque::with_capacity(MAX_QUEUED), playing: false }
    }

    fn push(&mut self, input: &[u8; CHUNK]) {
        if self.pending.len() == MAX_QUEUED {
            self.pending.drain(..CHUNK);
        }
        self.pending.extend(input);
    }

    fn fill(&mut self, output: &mut [u8; CHUNK]) {
        if !self.playing && self.pending.len() >= PREFILL {
            self.playing = true;
        }
        if self.playing && self.pending.len() >= CHUNK {
            let (a, b) = self.pending.as_slices();
            let split = a.len().min(CHUNK);
            output[..split].copy_from_slice(&a[..split]);
            output[split..].copy_from_slice(&b[..CHUNK - split]);
            self.pending.drain(..CHUNK);
        } else {
            self.playing = false;
            output.fill(0);
        }
    }
}

// Queue another buffer even during silence. Guest packet timing and SSH pauses
// must never drain the hardware queue and prevent later effects from playing.
unsafe extern "C" fn replenish(context: *mut c_void, queue: QueueRef, buffer: *mut AudioBuffer) {
    let samples = unsafe { &*context.cast::<Mutex<Samples>>() };
    let frames = unsafe { &mut *(*buffer).data.cast::<[u8; CHUNK]>() };
    if let Ok(mut samples) = samples.try_lock() {
        samples.fill(frames);
    } else {
        frames.fill(0);
    }
    unsafe {
        (*buffer).size = CHUNK as u32;
        AudioQueueEnqueueBuffer(queue, buffer, 0, ptr::null());
    }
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
    // The hardware callback can still refer to this allocation until disposal.
    samples: Box<Mutex<Samples>>,
}

impl Queue {
    fn new() -> io::Result<Self> {
        let mut samples = Box::new(Mutex::new(Samples::new()));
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
        check(
            unsafe {
                AudioQueueNewOutput(&format, replenish, ptr::from_mut(&mut *samples).cast(),
                                    ptr::null(), ptr::null(), 0, &mut raw)
            },
            "create audio output",
        )?;
        let queue = NonNull::new(raw).ok_or_else(|| io::Error::other("no audio output queue"))?;
        let output = Self { queue, samples };
        for _ in 0..BUFFER_COUNT {
            let mut buffer = ptr::null_mut();
            check(unsafe { AudioQueueAllocateBuffer(raw, CHUNK as u32, &mut buffer) }, "allocate audio buffer")?;
            if buffer.is_null() {
                return Err(io::Error::other("no audio buffer was allocated"));
            }
            unsafe {
                ptr::write_bytes((*buffer).data, 0, CHUNK);
                (*buffer).size = CHUNK as u32;
                check(AudioQueueEnqueueBuffer(raw, buffer, 0, ptr::null()), "queue audio")?;
            }
        }
        check(unsafe { AudioQueueStart(raw, ptr::null()) }, "start audio output")?;
        Ok(output)
    }

    fn push(&self, chunk: &[u8; CHUNK]) {
        self.samples.lock().unwrap().push(chunk);
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        unsafe { AudioQueueDispose(self.queue.as_ptr(), 1) };
    }
}

pub(super) fn play(mut pcm: impl Read) -> io::Result<()> {
    let mut chunk = [0; CHUNK];
    pcm.read_exact(&mut chunk)?;
    let output = Queue::new()?;
    loop {
        output.push(&chunk);
        pcm.read_exact(&mut chunk)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_recovers_after_a_gap_without_losing_the_next_onset() {
        let mut samples = Samples::new();
        let mut output = [0; CHUNK];
        for value in 1..=3 {
            samples.push(&[value; CHUNK]);
        }
        for value in 1..=3 {
            samples.fill(&mut output);
            assert_eq!(output, [value; CHUNK]);
        }
        samples.fill(&mut output);
        assert_eq!(output, [0; CHUNK]);
        samples.push(&[4; CHUNK]);
        samples.fill(&mut output);
        assert_eq!(output, [0; CHUNK]);
        for value in 5..=6 {
            samples.push(&[value; CHUNK]);
        }
        samples.fill(&mut output);
        assert_eq!(output, [4; CHUNK]);
    }
}
