//! Streaming, local control, and Windows integration shared by CLI and GUI.
pub mod autostart;
pub mod cli;
pub mod diagnostics;
pub mod ipc;
pub mod pipeline;
pub mod preview_shm;

pub use pipeline::BridgeEngine;

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Detach a private console created when launching from Explorer, while leaving
/// shared shells (PowerShell/cmd) untouched so CLI flags still print output.
pub fn release_private_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pid = 0;
    // SAFETY: the buffer has one writable entry. An Explorer launch creates a
    // private console owned solely by this process.
    unsafe {
        if GetConsoleProcessList(&mut pid, 1) == 1 && pid == std::process::id() {
            FreeConsole();
        }
    }
}
