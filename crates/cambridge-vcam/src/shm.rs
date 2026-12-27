use std::{
    io,
    mem::offset_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};

use cambridge_core::{CamBridgeError, Nv12Frame, Resolution, Result, VirtualCameraSink};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE},
    System::{
        Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READWRITE, UnmapViewOfFile,
        },
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
};

use crate::detect;

const STARTING: u32 = 1;
const READY: u32 = 2;
const STOPPING: u32 = 3;
const FRAME_HEADER_SIZE: usize = 32;

#[repr(C)]
struct QueueHeader {
    write_idx: AtomicU32,
    read_idx: AtomicU32,
    state: AtomicU32,
    offsets: [u32; 3],
    queue_type: u32,
    cx: u32,
    cy: u32,
    interval: u64,
    reserved: [u32; 8],
}

const FIRST_SLOT: usize = size_of::<QueueHeader>().next_multiple_of(32);
const _: () = {
    assert!(size_of::<QueueHeader>() == 80);
    assert!(offset_of!(QueueHeader, offsets) == 12);
    assert!(offset_of!(QueueHeader, cx) == 28);
    assert!(offset_of!(QueueHeader, interval) == 40);
    assert!(offset_of!(QueueHeader, reserved) == 48);
    assert!(FIRST_SLOT == 96);
};

struct Layout {
    offsets: [u32; 3],
    size: usize,
}

impl Layout {
    fn new(res: Resolution) -> Result<Self> {
        // Each start offset must fit the wire format, even if the total exceeds 4 GiB.
        if !res.is_valid_nv12() || res.y_plane_len() > u32::MAX as usize {
            return Err(CamBridgeError::InvalidConfig(format!(
                "invalid OBS dimensions {res:?}"
            )));
        }
        let stride = (FRAME_HEADER_SIZE + res.nv12_byte_len()).next_multiple_of(32);
        if FIRST_SLOT + 2 * stride > u32::MAX as usize {
            return Err(CamBridgeError::InvalidConfig(
                "OBS slot offset overflow".into(),
            ));
        }
        Ok(Self {
            offsets: std::array::from_fn(|i| (FIRST_SLOT + i * stride) as u32),
            size: FIRST_SLOT + 3 * stride,
        })
    }
}

struct Mapping {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    _handle: OwnedHandle,
}

// SAFETY: Kernel mappings are process-wide. The view has one owner and writes
// require exclusive access to the camera. No pointer escapes the module.
unsafe impl Send for Mapping {}

impl Mapping {
    fn create(name: &str, size: usize) -> Result<Self> {
        if detect::mapping_exists(name) {
            return Err(CamBridgeError::VirtualCameraConflict);
        }
        let name = detect::wide(name);
        // SAFETY: Pagefile-backed section with default security and terminated name.
        let raw = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null(),
                PAGE_READWRITE,
                (size >> 32) as u32,
                size as u32,
                name.as_ptr(),
            )
        };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: Capture last error before another Win32 call, then take ownership.
        let status = unsafe { GetLastError() };
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        // Another producer could win the race after OpenFileMappingW.
        if status == ERROR_ALREADY_EXISTS {
            return Err(CamBridgeError::VirtualCameraConflict);
        }
        Self::map(handle, FILE_MAP_ALL_ACCESS)
    }

    fn map(handle: OwnedHandle, access: u32) -> Result<Self> {
        // SAFETY: Map the entire section at offset zero for the lifetime of Self.
        let view = unsafe { MapViewOfFile(handle.as_raw_handle(), access, 0, 0, 0) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
            view,
            _handle: handle,
        })
    }

    fn header(&self) -> &QueueHeader {
        // SAFETY: Both producer and test reader map a complete page-aligned queue.
        unsafe { &*self.view.Value.cast::<QueueHeader>() }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: The view is live and uniquely owned. OwnedHandle closes next.
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}

/// Single producer for OBS Studio 33's DirectShow virtual camera.
pub struct ObsVirtualCamera {
    mapping: Option<Mapping>,
    layout: Layout,
    resolution: Resolution,
    fps: u32,
    frequency: u64,
}

impl ObsVirtualCamera {
    pub fn open(resolution: Resolution, fps: u32) -> Result<Self> {
        if !detect::is_obs_virtual_camera_installed() {
            return Err(CamBridgeError::VirtualCameraNotInstalled(
                detect::CLSID.into(),
            ));
        }
        Self::create_with_name(detect::NAME, resolution, fps)
    }

    fn create_with_name(name: &str, resolution: Resolution, fps: u32) -> Result<Self> {
        let layout = Layout::new(resolution)?;
        if !(1..=240).contains(&fps) {
            return Err(CamBridgeError::InvalidConfig(
                "fps must be in 1..=240".into(),
            ));
        }
        let mut frequency = 0;
        // SAFETY: Valid output pointer to a signed 64-bit counter.
        if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 || frequency <= 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mapping = Mapping::create(name, layout.size)?;
        // SAFETY: A new pagefile section is zeroed (Invalid state, zero indices,
        // video type and reserved bytes). Publish Starting after all metadata.
        unsafe {
            let header = mapping.view.Value.cast::<QueueHeader>();
            (*header).offsets = layout.offsets;
            (*header).cx = resolution.width;
            (*header).cy = resolution.height;
            (*header).interval = 10_000_000 / u64::from(fps);
        }
        mapping.header().state.store(STARTING, Ordering::Release);
        Ok(Self {
            mapping: Some(mapping),
            layout,
            resolution,
            fps,
            frequency: frequency as u64,
        })
    }
}

impl VirtualCameraSink for ObsVirtualCamera {
    fn resolution(&self) -> Resolution {
        self.resolution
    }

    fn fps(&self) -> u32 {
        self.fps
    }

    fn write_nv12(&mut self, frame: &Nv12Frame) -> Result<()> {
        let mapping = self
            .mapping
            .as_ref()
            .ok_or_else(|| CamBridgeError::VirtualCamera("queue closed".into()))?;
        if Resolution::new(frame.width, frame.height) != self.resolution
            || frame.data.len() != self.resolution.nv12_byte_len()
        {
            return Err(CamBridgeError::InvalidConfig(
                "frame does not match OBS queue".into(),
            ));
        }
        let mut ticks = 0;
        // SAFETY: Valid output pointer. Use wide arithmetic for long uptimes.
        if unsafe { QueryPerformanceCounter(&mut ticks) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let timestamp = (ticks as u128 * 1_000_000_000 / self.frequency as u128) as u64;
        let header = mapping.header();
        let inc = header
            .write_idx
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let offset = self.layout.offsets[inc as usize % 3] as usize;
        // SAFETY: Only locally verified offsets are used. Layout reserves an
        // aligned timestamp and the exact contiguous Y + UV length per slot.
        unsafe {
            let slot = mapping.view.Value.cast::<u8>().add(offset);
            slot.cast::<u64>().write(timestamp);
            ptr::copy_nonoverlapping(
                frame.data.as_ptr(),
                slot.add(FRAME_HEADER_SIZE),
                frame.data.len(),
            );
        }
        header.read_idx.store(inc, Ordering::Release);
        header.state.store(READY, Ordering::Release);
        Ok(())
    }

    fn close(&mut self) {
        if let Some(mapping) = self.mapping.take() {
            mapping.header().state.store(STOPPING, Ordering::Release);
        }
    }
}

impl Drop for ObsVirtualCamera {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests;
