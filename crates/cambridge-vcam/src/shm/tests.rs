use super::*;
use windows_sys::Win32::System::Memory::FILE_MAP_READ;

fn unique_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "OBSVirtualCamVideo_Test_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

// A second view tied to an immutable borrow of the exact producer. Only the
// view (for observing the atomic state) can outlive this borrow.
struct SharedMemoryReader<'a> {
    mapping: Mapping,
    camera: &'a ObsVirtualCamera,
}

impl<'a> SharedMemoryReader<'a> {
    fn new(camera: &'a ObsVirtualCamera) -> Self {
        let handle = camera
            .mapping
            .as_ref()
            .unwrap()
            ._handle
            .try_clone()
            .unwrap();
        Self {
            mapping: Mapping::map(handle, FILE_MAP_READ).unwrap(),
            camera,
        }
    }

    fn read(&self, index: usize) -> (u64, &[u8]) {
        let header = self.mapping.header();
        assert_eq!(header.state.load(Ordering::Acquire), READY);
        let offset = self.camera.layout.offsets[index] as usize;
        let length = self.camera.resolution().nv12_byte_len();
        // SAFETY: The view covers the layout derived at creation. The camera
        // is immutably borrowed while this slot is copied.
        unsafe {
            let base = self.mapping.view.Value.cast::<u8>().add(offset);
            (
                base.cast::<u64>().read(),
                std::slice::from_raw_parts(base.add(32), length),
            )
        }
    }
}

#[test]
fn publishes_aligned_slots_and_restarts() {
    let name = unique_name();
    let open = || ObsVirtualCamera::create_with_name(&name, Resolution::new(6, 4), 30);
    let mut camera = open().unwrap();
    assert!(detect::mapping_exists(&name));
    assert!(matches!(open(), Err(CamBridgeError::VirtualCameraConflict)));
    let view = SharedMemoryReader::new(&camera).mapping;
    let h = view.header();
    assert_eq!(h.state.load(Ordering::Acquire), STARTING);
    assert_eq!((h.cx, h.cy, h.interval, h.queue_type), (6, 4, 333333, 0));
    assert_eq!(h.offsets, [96, 192, 288]);
    assert!(h.offsets.iter().all(|v| v % 32 == 0));
    let mut frame = Nv12Frame::new_zeroed(6, 4, 0, 0).unwrap();
    let mut last = 0;
    for i in 1..=7 {
        frame.data.fill(i);
        frame.data[24..].fill(i + 100);
        camera.write_nv12(&frame).unwrap();
        assert_eq!(h.read_idx.load(Ordering::Acquire), i as u32);
        assert_eq!(h.write_idx.load(Ordering::Acquire), i as u32);
        let reader = SharedMemoryReader::new(&camera);
        let (ts, bytes) = reader.read(i as usize % 3);
        assert!(ts > 0 && ts >= last);
        assert_eq!(bytes, frame.data);
        last = ts;
    }
    assert_eq!(SharedMemoryReader::new(&camera).read(2).1[0], 5);
    camera.close();
    camera.close();
    assert!(camera.write_nv12(&frame).is_err());
    assert_eq!(h.state.load(Ordering::Acquire), STOPPING);
    drop(view);
    assert!(!detect::mapping_exists(&name));
    let camera = open().unwrap();
    let view = SharedMemoryReader::new(&camera).mapping;
    drop(camera);
    assert_eq!(view.header().state.load(Ordering::Acquire), STOPPING);
}

#[test]
fn publishes_full_hd_pattern_across_index_wrap() {
    let mut camera =
        ObsVirtualCamera::create_with_name(&unique_name(), Resolution::new(1920, 1080), 30)
            .unwrap();
    let mut pattern = crate::TestPatternGenerator::new(1920, 1080);
    let mut frame = Nv12Frame::new_zeroed(1920, 1080, 0, 0).unwrap();
    camera
        .mapping
        .as_ref()
        .unwrap()
        .header()
        .write_idx
        .store(u32::MAX, Ordering::Relaxed);
    for i in 0..=2 {
        pattern
            .render(i, std::time::Duration::from_millis(i * 33), &mut frame)
            .unwrap();
        camera.write_nv12(&frame).unwrap();
        let reader = SharedMemoryReader::new(&camera);
        assert_eq!(
            reader.mapping.header().read_idx.load(Ordering::Acquire),
            i as u32
        );
        assert_eq!(reader.read(i as usize).1, frame.data);
    }
}

#[test]
fn rejects_invalid_input_before_publishing() {
    let name = unique_name();
    let res = Resolution::new(4, 2);
    assert!(ObsVirtualCamera::create_with_name(&name, res, 0).is_err());
    assert!(Layout::new(Resolution::new(3, 2)).is_err());
    assert!(Layout::new(Resolution::new(65536, 65536)).is_err());
    assert!(Layout::new(Resolution::new(32768, 32768)).unwrap().size > u32::MAX as usize);
    let mut camera = ObsVirtualCamera::create_with_name(&name, res, 30).unwrap();
    let mut frame = Nv12Frame::new_zeroed(2, 4, 0, 0).unwrap();
    assert!(camera.write_nv12(&frame).is_err());
    frame.width = 4;
    frame.height = 2;
    frame.data.pop();
    assert!(camera.write_nv12(&frame).is_err());
    assert_eq!(
        camera
            .mapping
            .as_ref()
            .unwrap()
            .header()
            .write_idx
            .load(Ordering::Acquire),
        0
    );
}
