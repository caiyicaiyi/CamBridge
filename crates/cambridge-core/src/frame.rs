use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{CamBridgeError, Result};

/// Compute aspect-preserving even dimensions bounded by `(max_width, max_height)`.
pub fn preview_dimensions(src: Resolution, max_width: u32, max_height: u32) -> Resolution {
    let max_w = max_width.max(2) & !1;
    let max_h = max_height.max(2) & !1;
    if src.width <= max_w && src.height <= max_h {
        return Resolution::new(src.width.max(2) & !1, src.height.max(2) & !1);
    }
    let w_by_h = (u64::from(src.width) * u64::from(max_h)) / u64::from(src.height.max(1));
    let (w, h) = if w_by_h <= u64::from(max_w) {
        (w_by_h as u32, max_h)
    } else {
        let h_by_w = (u64::from(src.height) * u64::from(max_w)) / u64::from(src.width.max(1));
        (max_w, h_by_w as u32)
    };
    Resolution::new((w & !1).max(2), (h & !1).max(2))
}

/// Bounded recycler for raw NV12 byte buffers so 1080p30 decoding avoids ~90 MiB/s heap churn.
#[derive(Debug)]
pub struct Nv12BufferPool {
    capacity: usize,
    buffers: Mutex<Vec<Vec<u8>>>,
}

impl Nv12BufferPool {
    pub fn new(capacity: usize) -> Arc<Self> {
        let cap = capacity.max(1);
        Arc::new(Self {
            capacity: cap,
            buffers: Mutex::new(Vec::with_capacity(cap)),
        })
    }

    /// Take a buffer of exact `byte_len`, reusing a pooled allocation when available.
    pub fn checkout(&self, byte_len: usize) -> Vec<u8> {
        let mut guard = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|b| b.len() == byte_len) {
            return guard.swap_remove(pos);
        }
        if let Some(mut buf) = guard.pop() {
            buf.resize(byte_len, 0);
            return buf;
        }
        drop(guard);
        vec![0u8; byte_len]
    }

    /// Return a buffer to the pool if space remains; excess buffers are dropped immediately.
    pub fn recycle(&self, buf: Vec<u8>) {
        if buf.is_empty() {
            return;
        }
        let mut guard = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < self.capacity {
            guard.push(buf);
        }
    }

    pub fn clear(&self) {
        self.buffers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Resolution {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub const fn nv12_byte_len(self) -> usize {
        self.y_plane_len() + self.uv_plane_len()
    }

    pub const fn checked_nv12_byte_len(self) -> Option<usize> {
        let Some(y) = (self.width as usize).checked_mul(self.height as usize) else {
            return None;
        };
        y.checked_add(y / 2)
    }

    pub const fn y_plane_len(self) -> usize {
        (self.width as usize) * (self.height as usize)
    }

    pub const fn uv_plane_len(self) -> usize {
        ((self.width as usize) * (self.height as usize)) / 2
    }

    pub const fn is_valid_nv12(self) -> bool {
        self.width >= 2
            && self.height >= 2
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    Nv12,
    Rgba8,
}

/// Tightly-packed NV12 video frame (Y plane: W*H, interleaved UV plane: W*H/2).
#[derive(Debug, Clone)]
pub struct Nv12Frame {
    pub width: u32,
    pub height: u32,
    /// Monotonic capture/decode timestamp in nanoseconds.
    pub timestamp_ns: u64,
    /// Sequence number assigned by producer/decoder.
    pub sequence: u64,
    /// Contiguous buffer: `[Y plane (W*H) | UV plane (W*H/2)]`.
    pub data: Vec<u8>,
}

impl Nv12Frame {
    pub fn new(
        width: u32,
        height: u32,
        timestamp_ns: u64,
        sequence: u64,
        data: Vec<u8>,
    ) -> Result<Self> {
        let res = Resolution::new(width, height);
        if !res.is_valid_nv12() {
            return Err(CamBridgeError::InvalidConfig(format!(
                "invalid NV12 resolution {width}x{height}"
            )));
        }
        let expected = res.nv12_byte_len();
        if data.len() != expected {
            return Err(CamBridgeError::InvalidConfig(format!(
                "NV12 buffer size mismatch: got {}, expected {} for {}x{}",
                data.len(),
                expected,
                width,
                height
            )));
        }
        Ok(Self {
            width,
            height,
            timestamp_ns,
            sequence,
            data,
        })
    }

    pub fn new_zeroed(width: u32, height: u32, timestamp_ns: u64, sequence: u64) -> Result<Self> {
        let res = Resolution::new(width, height);
        if !res.is_valid_nv12() {
            return Err(CamBridgeError::InvalidConfig(format!(
                "invalid NV12 resolution {width}x{height}"
            )));
        }
        let mut data = vec![0u8; res.nv12_byte_len()];
        // Neutral chroma (128) so zeroed NV12 renders black instead of green.
        let y_len = res.y_plane_len();
        data[y_len..].fill(128);
        Ok(Self {
            width,
            height,
            timestamp_ns,
            sequence,
            data,
        })
    }

    pub fn y_plane(&self) -> &[u8] {
        let y_len = (self.width as usize) * (self.height as usize);
        &self.data[..y_len]
    }

    pub fn uv_plane(&self) -> &[u8] {
        let y_len = (self.width as usize) * (self.height as usize);
        &self.data[y_len..]
    }

    pub fn planes_mut(&mut self) -> (&mut [u8], &mut [u8]) {
        let y_len = (self.width as usize) * (self.height as usize);
        self.data.split_at_mut(y_len)
    }
}

/// Tightly-packed RGBA8 frame used exclusively for optional GUI preview.
#[derive(Debug, Clone)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub sequence: u64,
    pub data: Vec<u8>,
}

#[derive(Debug)]
struct QueueState<T> {
    items: VecDeque<T>,
    closed: bool,
}

/// Bounded drop-oldest frame queue for low-latency real-time video streaming.
/// Never allows unbounded memory growth or multi-frame latency buildup.
#[derive(Debug)]
pub struct BoundedFrameQueue<T> {
    capacity: usize,
    inner: Mutex<QueueState<T>>,
    not_empty: Condvar,
    dropped_count: AtomicU64,
}

impl<T> BoundedFrameQueue<T> {
    pub fn new(capacity: usize) -> Arc<Self> {
        let cap = capacity.max(1);
        Arc::new(Self {
            capacity: cap,
            inner: Mutex::new(QueueState {
                items: VecDeque::with_capacity(cap),
                closed: false,
            }),
            not_empty: Condvar::new(),
            dropped_count: AtomicU64::new(0),
        })
    }

    /// Push a frame; if the queue is full, drops and returns the oldest queued frame so callers can recycle buffers.
    pub fn push_drop_oldest_returning(&self, item: T) -> Option<T> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed {
            return Some(item);
        }
        let mut evicted = None;
        while guard.items.len() >= self.capacity {
            evicted = guard.items.pop_front();
            self.dropped_count.fetch_add(1, Ordering::Relaxed);
        }
        guard.items.push_back(item);
        self.not_empty.notify_one();
        evicted
    }

    /// Push a frame; if the queue is full, drops the oldest queued frame and returns `true` if a drop occurred.
    pub fn push_drop_oldest(&self, item: T) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed {
            return false;
        }
        let mut dropped = false;
        while guard.items.len() >= self.capacity {
            guard.items.pop_front();
            self.dropped_count.fetch_add(1, Ordering::Relaxed);
            dropped = true;
        }
        guard.items.push_back(item);
        self.not_empty.notify_one();
        dropped
    }

    /// Pop the next frame, blocking up to `timeout` until a frame arrives or the queue closes.
    pub fn pop_timeout(&self, timeout: Duration) -> Option<T> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let (mut guard, _) = self
            .not_empty
            .wait_timeout_while(guard, timeout, |state| {
                state.items.is_empty() && !state.closed
            })
            .unwrap_or_else(|e| e.into_inner());
        guard.items.pop_front()
    }

    pub fn try_pop(&self) -> Option<T> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .pop_front()
    }

    pub fn clear(&self) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .clear();
    }

    pub fn close(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed = true;
        self.not_empty.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).closed
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped_count.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_queue_drops_oldest() {
        let q = BoundedFrameQueue::new(2);
        assert!(!q.push_drop_oldest(1));
        assert!(!q.push_drop_oldest(2));
        assert!(q.push_drop_oldest(3));
        assert_eq!(q.dropped_count(), 1);
        assert_eq!(q.try_pop(), Some(2));
        assert_eq!(q.try_pop(), Some(3));
        assert_eq!(q.try_pop(), None);
    }

    #[test]
    fn nv12_zeroed_has_neutral_chroma() {
        let f = Nv12Frame::new_zeroed(16, 16, 123, 1).unwrap();
        assert_eq!(f.y_plane().len(), 256);
        assert_eq!(f.uv_plane().len(), 128);
        assert!(f.y_plane().iter().all(|&b| b == 0));
        assert!(f.uv_plane().iter().all(|&b| b == 128));
    }

    #[test]
    fn close_wakes_blocked_consumer_and_rejects_late_pushes() {
        let q = BoundedFrameQueue::<u32>::new(2);
        let q_waiter = q.clone();
        let started = std::time::Instant::now();
        let handle = std::thread::spawn(move || q_waiter.pop_timeout(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(30));
        q.close();
        assert_eq!(handle.join().unwrap(), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!q.push_drop_oldest(42));
        assert!(q.is_empty());
    }

    #[test]
    fn buffer_pool_reuses_allocation_and_respects_capacity() {
        let pool = Nv12BufferPool::new(2);
        let b1 = pool.checkout(64);
        let ptr = b1.as_ptr();
        pool.recycle(b1);
        let b2 = pool.checkout(64);
        assert_eq!(b2.as_ptr(), ptr);
        pool.recycle(b2);
        pool.recycle(vec![0u8; 64]);
        pool.recycle(vec![0u8; 64]);
        assert_eq!(pool.buffers.lock().unwrap().len(), 2);
    }

    #[test]
    fn preview_dimensions_preserve_aspect_and_even_bounds() {
        assert_eq!(
            preview_dimensions(Resolution::new(1920, 1080), 640, 360),
            Resolution::new(640, 360)
        );
        assert_eq!(
            preview_dimensions(Resolution::new(1080, 1920), 640, 360),
            Resolution::new(202, 360)
        );
        assert_eq!(
            preview_dimensions(Resolution::new(320, 240), 640, 360),
            Resolution::new(320, 240)
        );
    }
}
