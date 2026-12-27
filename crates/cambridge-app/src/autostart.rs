use std::{env, io, path::Path, ptr::null_mut};

use cambridge_core::Result;
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
    System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    },
};

use crate::wide;

pub const AUTOSTART_VALUE_NAME: &str = "CamBridge";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn format_autostart_command(exe_path: &Path) -> String {
    format!("\"{}\" --tray", exe_path.display())
}

/// A stale entry for a different executable does not start this installation.
pub fn is_autostart_enabled() -> Result<bool> {
    let expected = wide(&format_autostart_command(&env::current_exe()?));
    let mut actual = vec![0u16; expected.len()];
    let mut bytes = (actual.len() * 2) as u32;
    // SAFETY: Both names are terminated. The size is the writable byte capacity.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            wide(AUTOSTART_VALUE_NAME).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            actual.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    check_entry(status, &actual, &expected)
}

fn check_entry(status: u32, actual: &[u16], expected: &[u16]) -> Result<bool> {
    match status {
        ERROR_SUCCESS => Ok(actual == expected),
        ERROR_FILE_NOT_FOUND | ERROR_MORE_DATA => Ok(false),
        code => Err(io::Error::from_raw_os_error(code as i32).into()),
    }
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    let key = wide(RUN);
    let value = wide(AUTOSTART_VALUE_NAME);
    let status = if enabled {
        let command = wide(&format_autostart_command(&env::current_exe()?));
        // SAFETY: The UTF-16 command byte count includes its terminating NUL.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        }
    } else {
        // SAFETY: Only the named value under HKCU is removed. Both names are terminated.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) }
    };
    match status {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND if !enabled => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_current_stale_missing_and_unreadable_entries() {
        let expected = wide("expected");
        assert!(check_entry(ERROR_SUCCESS, &expected, &expected).unwrap());
        assert!(!check_entry(ERROR_SUCCESS, &wide("previous"), &expected).unwrap());
        assert!(!check_entry(ERROR_FILE_NOT_FOUND, &[], &expected).unwrap());
        assert!(!check_entry(ERROR_MORE_DATA, &[], &expected).unwrap());
        assert!(
            check_entry(
                windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED,
                &[],
                &expected
            )
            .is_err()
        );
    }

    #[test]
    fn quotes_the_executable_only() {
        assert_eq!(
            format_autostart_command(Path::new(r"C:\应用 程序\CamBridge.exe")),
            r#""C:\应用 程序\CamBridge.exe" --tray"#
        );
    }
}
