use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS},
    System::{
        Memory::{FILE_MAP_READ, OpenFileMappingW},
        Registry::{HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW},
    },
};

pub(crate) const NAME: &str = "OBSVirtualCamVideo";
pub(crate) const CLSID: &str = r"CLSID\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}";

pub(crate) fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain([0]).collect()
}

pub fn is_obs_virtual_camera_installed() -> bool {
    let mut key = null_mut();
    // SAFETY: The key name is terminated and the out pointer is writable.
    unsafe {
        if RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            wide(CLSID).as_ptr(),
            0,
            KEY_READ,
            &mut key,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        RegCloseKey(key);
    }
    true
}

pub(crate) fn mapping_exists(name: &str) -> bool {
    // SAFETY: The name is terminated. We own any non-null returned handle.
    unsafe {
        let handle = OpenFileMappingW(FILE_MAP_READ, 0, wide(name).as_ptr());
        if handle.is_null() {
            return false;
        }
        CloseHandle(handle);
    }
    true
}

/// A reader can briefly keep the mapping alive after the producer shuts down.
pub fn is_virtual_camera_busy() -> bool {
    mapping_exists(NAME)
}
