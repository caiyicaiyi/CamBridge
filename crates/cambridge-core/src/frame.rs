use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{CamBridgeError, Result};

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
        (self.width as usize) * (self.height as usize) * 3 / 2
    }

    pub const fn y_plane_len(self) -> usize {
        (self.width as usize) * (self.height as usize)
    }

    pub const fn uv_plane_len(self) -> usize {
        (self.width as usize) * (self.height as usize) / 2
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

/// Bounded drop-oldest frame queue for low-latency real-time video streaming.
/// Never allows unbounded memory growth or multi-frame latency buildup.
#[derive(Debug)]
pub struct BoundedFrameQueue<T> {
    capacity: usize,
    inner: Mutex<VecDeque<T>>,
    not_empty: Condvar,
    closed: AtomicBool,
    dropped_count: AtomicU64,
}

impl<T> BoundedFrameQueue<T> {
    pub fn new(capacity: usize) -> Arc<Self> {
        let cap = capacity.max(1);
        Arc::new(Self {
            capacity: cap,
            inner: Mutex::new(VecDeque::with_capacity(cap)),
            not_empty: Condvar::new(),
            closed: AtomicBool::new(false),
            dropped_count: AtomicU64::new(0),
        })
    }

    /// Push a frame; if the queue is full, drops the oldest queued frame and returns `true` if a drop occurred.
    pub fn push_drop_oldest(&self, item: T) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut dropped = false;
        while guard.len() >= self.capacity {
            guard.pop_front();
            self.dropped_count.fetch_add(1, Ordering::Relaxed);
            dropped = true;
        }
        guard.push_back(item);
        self.not_empty.notify_one();
        dropped
    }

    /// Pop the next frame, blocking up to `timeout` until a frame arrives or the queue closes.
    pub fn pop_timeout(&self, timeout: Duration) -> Option<T> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() && !self.closed.load(Ordering::Acquire) {
            let (g, _) = self
                .not_empty
                .wait_timeout(guard, timeout)
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
        guard.pop_front()
    }

    pub fn try_pop(&self) -> Option<T> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    pub fn clear(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.not_empty.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped_count.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).len()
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
}
