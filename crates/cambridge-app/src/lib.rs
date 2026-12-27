//! Streaming, local control, and Windows integration shared by CLI and GUI.
pub mod autostart;
pub mod cli;
pub mod diagnostics;
pub mod ipc;
pub mod pipeline;

pub use pipeline::BridgeEngine;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
