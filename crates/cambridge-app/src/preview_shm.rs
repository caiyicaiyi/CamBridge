//! Lock-free seqlock shared memory channel for downscaled RGBA preview frames.

use std::{
    io,
    mem::offset_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::atomic::{AtomicU32, AtomicU64, Ordering, fence},
};

use cambridge_core::{CamBridgeError, Result, RgbaFrame};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::Memory::{
        CreateFileMappingW, FILE_MAP_ALL_ACCESS, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS,
        MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
    },
};

use crate::wide;

pub const PREVIEW_SHM_NAME: &str = r"Local\CamBridge-Preview-v1";
pub const MAX_PREVIEW_WIDTH: u32 = 640;
pub const MAX_PREVIEW_HEIGHT: u32 = 360;
pub const MAX_PREVIEW_BYTES: usize =
    (MAX_PREVIEW_WIDTH as usize) * (MAX_PREVIEW_HEIGHT as usize) * 4;

#[repr(C)]
struct PreviewHeader {
    seq: AtomicU64,
    width: AtomicU32,
    height: AtomicU32,
    active: AtomicU32,
    _pad: u32,
}

const PIXEL_OFFSET: usize = size_of::<PreviewHeader>();
const TOTAL_SIZE: usize = PIXEL_OFFSET + MAX_PREVIEW_BYTES;

const _: () = {
    assert!(offset_of!(PreviewHeader, seq) == 0);
    assert!(offset_of!(PreviewHeader, width) == 8);
    assert!(offset_of!(PreviewHeader, height) == 12);
    assert!(offset_of!(PreviewHeader, active) == 16);
    assert!(size_of::<PreviewHeader>() == 24);
    assert!(MAX_PREVIEW_BYTES == 921_600);
};

struct Mapping {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    _handle: OwnedHandle,
}

// SAFETY: Kernel mappings are process-wide. Access is synchronized via the
// seqlock header and unique ownership of the writer/reader instance.
unsafe impl Send for Mapping {}
unsafe impl Sync for Mapping {}

impl Mapping {
    fn map(handle: OwnedHandle, access: u32) -> Result<Self> {
        // SAFETY: Map the entire fixed-size preview section starting at offset 0.
        let view = unsafe { MapViewOfFile(handle.as_raw_handle(), access, 0, 0, TOTAL_SIZE) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
            view,
            _handle: handle,
        })
    }

    fn header(&self) -> &PreviewHeader {
        // SAFETY: MapViewOfFile returns a page-aligned base covering TOTAL_SIZE >= size_of::<PreviewHeader>().
        unsafe { &*self.view.Value.cast::<PreviewHeader>() }
    }

    fn pixels_ptr(&self) -> *const u8 {
        // SAFETY: PIXEL_OFFSET + MAX_PREVIEW_BYTES == TOTAL_SIZE.
        unsafe { self.view.Value.cast::<u8>().add(PIXEL_OFFSET) }
    }

    fn pixels_mut_ptr(&self) -> *mut u8 {
        // SAFETY: Caller has exclusive write access to the mapping.
        unsafe { self.view.Value.cast::<u8>().add(PIXEL_OFFSET) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: The mapped view is live and uniquely owned. OwnedHandle closes right after.
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}

fn checked_rgba_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    let len = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    (len <= MAX_PREVIEW_BYTES).then_some(len)
}

/// Single-writer seqlock shared memory publisher owned by the Tray Daemon.
pub struct PreviewShmWriter {
    mapping: Mapping,
}

impl PreviewShmWriter {
    pub fn create() -> Result<Self> {
        Self::create_with_name(PREVIEW_SHM_NAME)
    }

    pub fn create_with_name(name: &str) -> Result<Self> {
        let name_w = wide(name);
        // SAFETY: Pagefile-backed section with default security and NUL-terminated name.
        let raw = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null(),
                PAGE_READWRITE,
                (TOTAL_SIZE >> 32) as u32,
                TOTAL_SIZE as u32,
                name_w.as_ptr(),
            )
        };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: raw is a newly created or opened kernel mapping handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mapping = Mapping::map(handle, FILE_MAP_ALL_ACCESS)?;
        let header = mapping.header();
        header.active.store(0, Ordering::Release);
        header.width.store(0, Ordering::Release);
        header.height.store(0, Ordering::Release);
        header.seq.store(0, Ordering::Release);
        Ok(Self { mapping })
    }

    pub fn set_active(&self, active: bool) {
        let header = self.mapping.header();
        header.active.store(u32::from(active), Ordering::Release);
        if !active {
            header.width.store(0, Ordering::Release);
            header.height.store(0, Ordering::Release);
        }
    }

    pub fn is_active(&self) -> bool {
        self.mapping.header().active.load(Ordering::Acquire) != 0
    }

    pub fn seq(&self) -> u64 {
        self.mapping.header().seq.load(Ordering::Acquire)
    }

    /// Publish an RGBA frame using an odd->write->even seqlock transition.
    pub fn write_rgba(&self, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
        let Some(expected) = checked_rgba_len(width, height) else {
            return Err(CamBridgeError::InvalidConfig(format!(
                "preview dimensions {width}x{height} exceed {MAX_PREVIEW_WIDTH}x{MAX_PREVIEW_HEIGHT} or are empty"
            )));
        };
        if rgba.len() != expected {
            return Err(CamBridgeError::InvalidConfig(format!(
                "preview RGBA buffer size mismatch: got {}, expected {expected}",
                rgba.len()
            )));
        }
        let header = self.mapping.header();
        let current = header.seq.load(Ordering::Relaxed);
        let odd = if current & 1 == 0 {
            current.wrapping_add(1)
        } else {
            current
        };
        header.seq.store(odd, Ordering::Release);
        fence(Ordering::Release);
        header.width.store(width, Ordering::Release);
        header.height.store(height, Ordering::Release);
        header.active.store(1, Ordering::Release);
        // SAFETY: expected <= MAX_PREVIEW_BYTES and rgba.len() == expected.
        unsafe {
            ptr::copy_nonoverlapping(rgba.as_ptr(), self.mapping.pixels_mut_ptr(), expected);
        }
        fence(Ordering::Release);
        header.seq.store(odd.wrapping_add(1), Ordering::Release);
        Ok(())
    }
}

/// Lock-free seqlock shared memory reader owned by the on-demand GUI process.
pub struct PreviewShmReader {
    mapping: Mapping,
    last_seq: u64,
    scratch: Vec<u8>,
}

impl PreviewShmReader {
    pub fn open() -> Result<Self> {
        Self::open_with_name(PREVIEW_SHM_NAME)
    }

    pub fn open_with_name(name: &str) -> Result<Self> {
        let name_w = wide(name);
        // SAFETY: Read-only access with NUL-terminated name.
        let raw = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, name_w.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: raw is a valid mapping handle owned by OwnedHandle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mapping = Mapping::map(handle, FILE_MAP_READ)?;
        Ok(Self {
            mapping,
            last_seq: 0,
            scratch: Vec::new(),
        })
    }

    pub fn is_active(&self) -> bool {
        self.mapping.header().active.load(Ordering::Acquire) != 0
    }

    pub fn last_seq(&self) -> u64 {
        self.last_seq
    }

    pub fn reset_last_seq(&mut self) {
        self.last_seq = 0;
    }

    /// Reads a new frame into `out` if `active != 0` and an even unseen sequence is complete.
    pub fn read_into(&mut self, out: &mut RgbaFrame) -> bool {
        let header = self.mapping.header();
        if header.active.load(Ordering::Acquire) == 0 {
            return false;
        }
        let seq1 = header.seq.load(Ordering::Acquire);
        if seq1 == 0 || (seq1 & 1) != 0 || seq1 == self.last_seq {
            return false;
        }
        let width = header.width.load(Ordering::Acquire);
        let height = header.height.load(Ordering::Acquire);
        let Some(byte_len) = checked_rgba_len(width, height) else {
            return false;
        };
        self.scratch.resize(byte_len, 0);
        // SAFETY: byte_len <= MAX_PREVIEW_BYTES and scratch has exact length byte_len.
        unsafe {
            ptr::copy_nonoverlapping(
                self.mapping.pixels_ptr(),
                self.scratch.as_mut_ptr(),
                byte_len,
            );
        }
        fence(Ordering::Acquire);
        let seq2 = header.seq.load(Ordering::Acquire);
        if seq1 != seq2 || header.active.load(Ordering::Acquire) == 0 {
            return false;
        }
        std::mem::swap(&mut out.data, &mut self.scratch);
        out.width = width;
        out.height = height;
        out.sequence = seq2 / 2;
        self.last_seq = seq2;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_name(tag: &str) -> String {
        use std::sync::atomic::AtomicU64;
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!(
            r"Local\CamBridge-Preview-test-{tag}-{}-{id}",
            std::process::id()
        )
    }

    fn empty_frame() -> RgbaFrame {
        RgbaFrame {
            width: 0,
            height: 0,
            sequence: 0,
            data: Vec::new(),
        }
    }

    #[test]
    fn roundtrip_and_seqlock_monotonicity() {
        let name = unique_name("roundtrip");
        let writer = PreviewShmWriter::create_with_name(&name).unwrap();
        let mut reader = PreviewShmReader::open_with_name(&name).unwrap();
        let mut frame = empty_frame();

        assert!(!reader.is_active());
        assert!(!reader.read_into(&mut frame));

        let px1 = vec![0xAAu8; 4 * 2 * 4];
        writer.write_rgba(4, 2, &px1).unwrap();
        assert_eq!(writer.seq(), 2);
        assert!(reader.read_into(&mut frame));
        assert_eq!((frame.width, frame.height, frame.sequence), (4, 2, 1));
        assert_eq!(frame.data, px1);
        assert_eq!(reader.last_seq(), 2);

        // Same sequence is skipped until writer publishes a newer frame.
        assert!(!reader.read_into(&mut frame));

        let px2 = vec![0x55u8; 8 * 4 * 4];
        writer.write_rgba(8, 4, &px2).unwrap();
        assert_eq!(writer.seq(), 4);
        assert!(reader.read_into(&mut frame));
        assert_eq!((frame.width, frame.height, frame.sequence), (8, 4, 2));
        assert_eq!(frame.data, px2);
        assert_eq!(reader.last_seq(), 4);
    }

    #[test]
    fn inactive_and_odd_seq_are_skipped() {
        let name = unique_name("inactive");
        let writer = PreviewShmWriter::create_with_name(&name).unwrap();
        let mut reader = PreviewShmReader::open_with_name(&name).unwrap();
        let mut frame = empty_frame();

        let px = vec![42u8; 2 * 2 * 4];
        writer.write_rgba(2, 2, &px).unwrap();
        writer.set_active(false);
        assert!(!reader.is_active());
        assert!(!reader.read_into(&mut frame));

        // Simulate an in-progress writer (odd sequence) with active=1.
        writer.set_active(true);
        writer.mapping.header().seq.store(3, Ordering::Release);
        assert!(!reader.read_into(&mut frame));
    }

    #[test]
    fn oversized_and_mismatched_frames_are_rejected() {
        let name = unique_name("oversized");
        let writer = PreviewShmWriter::create_with_name(&name).unwrap();

        let oversized = vec![0u8; MAX_PREVIEW_BYTES + 4];
        assert!(writer.write_rgba(640, 361, &oversized).is_err());
        assert!(writer.write_rgba(0, 10, &[]).is_err());
        assert!(writer.write_rgba(4, 4, &[0u8; 16]).is_err());
        assert_eq!(writer.seq(), 0);
        assert!(!writer.is_active());
    }
}
