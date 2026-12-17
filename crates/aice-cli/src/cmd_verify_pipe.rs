use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_VERIFY_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PIPE_CAPTURE_BYTES: usize = MAX_VERIFY_CAPTURE_BYTES / 2;
const MARKER_RESERVE_BYTES: usize = 96;
const PIPE_DRAIN_DEADLINE: Duration = Duration::from_millis(150);

#[derive(Debug)]
pub struct BoundedPipeBuffer {
    head: Vec<u8>,
    tail: Vec<u8>,
    head_cap: usize,
    tail_cap: usize,
    tail_pos: usize,
    tail_len: usize,
    dropped_bytes: u64,
    total_bytes: u64,
}

impl BoundedPipeBuffer {
    pub fn new(max_bytes: usize) -> Self {
        let usable = if max_bytes > MARKER_RESERVE_BYTES * 2 {
            max_bytes - MARKER_RESERVE_BYTES
        } else {
            max_bytes
        };
        let head_cap = usable / 2;
        let tail_cap = usable.saturating_sub(head_cap);
        Self {
            head: Vec::new(),
            tail: Vec::new(),
            head_cap,
            tail_cap,
            tail_pos: 0,
            tail_len: 0,
            dropped_bytes: 0,
            total_bytes: 0,
        }
    }

    pub fn push(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.total_bytes = self.total_bytes.saturating_add(data.len() as u64);
        let mut rem = data;
        if self.head.len() < self.head_cap {
            let take = (self.head_cap - self.head.len()).min(rem.len());
            self.head.extend_from_slice(&rem[..take]);
            rem = &rem[take..];
        }
        if rem.is_empty() {
            return;
        }
        if self.tail_cap == 0 {
            self.dropped_bytes = self.dropped_bytes.saturating_add(rem.len() as u64);
            return;
        }
        if rem.len() >= self.tail_cap {
            let skip = (self.tail_len as u64).saturating_add((rem.len() - self.tail_cap) as u64);
            self.dropped_bytes = self.dropped_bytes.saturating_add(skip);
            self.tail.clear();
            self.tail.extend_from_slice(&rem[rem.len() - self.tail_cap..]);
            self.tail_pos = 0;
            self.tail_len = self.tail_cap;
            return;
        }
        if self.tail.len() < self.tail_cap {
            let space = self.tail_cap - self.tail.len();
            if rem.len() <= space {
                self.tail.extend_from_slice(rem);
                self.tail_len = self.tail.len();
            } else {
                self.tail.extend_from_slice(&rem[..space]);
                self.tail_len = self.tail_cap;
                let rest = &rem[space..];
                self.tail[..rest.len()].copy_from_slice(rest);
                self.tail_pos = rest.len() % self.tail_cap;
                self.dropped_bytes = self.dropped_bytes.saturating_add(rest.len() as u64);
            }
            return;
        }
        let first = (self.tail_cap - self.tail_pos).min(rem.len());
        self.tail[self.tail_pos..self.tail_pos + first].copy_from_slice(&rem[..first]);
        let second = rem.len() - first;
        if second > 0 {
            self.tail[..second].copy_from_slice(&rem[first..]);
        }
        self.tail_pos = (self.tail_pos + rem.len()) % self.tail_cap;
        self.dropped_bytes = self.dropped_bytes.saturating_add(rem.len() as u64);
    }

    pub fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn retained_bytes(&self) -> usize {
        self.head.len() + self.tail.len()
    }

    pub fn finalize(&self) -> Vec<u8> {
        if self.dropped_bytes == 0 {
            let mut out = Vec::with_capacity(self.head.len() + self.tail.len());
            out.extend_from_slice(&self.head);
            out.extend_from_slice(&self.tail);
            return out;
        }
        let marker = format!(
            "\n... [aice verify: {} bytes omitted in 2 MiB RAM cap] ...\n",
            self.dropped_bytes
        );
        let mut out = Vec::with_capacity(self.head.len() + marker.len() + self.tail.len());
        out.extend_from_slice(&self.head);
        out.extend_from_slice(marker.as_bytes());
        if !self.tail.is_empty() {
            out.extend_from_slice(&self.tail[self.tail_pos..]);
            out.extend_from_slice(&self.tail[..self.tail_pos]);
        }
        out
    }
}

pub(crate) struct PipeCapture {
    pub buf: Arc<Mutex<BoundedPipeBuffer>>,
    pub done: Arc<AtomicBool>,
    pub handle: thread::JoinHandle<()>,
}

struct DoneOnDrop(Arc<AtomicBool>);
impl Drop for DoneOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(crate) fn elapsed_millis_u64(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}

pub(crate) fn spawn_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
    start: Instant,
    last_activity_ms: Arc<AtomicU64>,
) -> PipeCapture {
    let buf = Arc::new(Mutex::new(BoundedPipeBuffer::new(MAX_PIPE_CAPTURE_BYTES)));
    let done = Arc::new(AtomicBool::new(false));
    let shared = Arc::clone(&buf);
    let done_flag = Arc::clone(&done);
    let handle = thread::spawn(move || {
        let _guard = DoneOnDrop(done_flag);
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    last_activity_ms.fetch_max(elapsed_millis_u64(start), Ordering::Relaxed);
                    if let Ok(mut guard) = shared.lock() {
                        guard.push(&chunk[..n]);
                    }
                }
            }
        }
    });
    PipeCapture { buf, done, handle }
}

pub(crate) fn wait_pipes_bounded(out_pipe: Option<&PipeCapture>, err_pipe: Option<&PipeCapture>) {
    let deadline = Instant::now() + PIPE_DRAIN_DEADLINE;
    while Instant::now() < deadline {
        let out_done = out_pipe.is_none_or(|p| p.done.load(Ordering::Acquire));
        let err_done = err_pipe.is_none_or(|p| p.done.load(Ordering::Acquire));
        if out_done && err_done {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
}
