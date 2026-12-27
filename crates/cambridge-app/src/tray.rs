//! System tray menu and icon helpers shared by the single-process Win32 desktop UI.

use anyhow::Result;
use cambridge_core::{IpcCommand, PipelineState};
use tray_icon::{
    TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuItem, PredefinedMenuItem},
};

pub const TITLE: &str = "CamBridge — 手机虚拟摄像头";

pub fn create_tray() -> Result<TrayIcon> {
    let menu = Menu::new();
    for (id, label) in [
        ("show", "打开主窗口"),
        ("start", "启动摄像头"),
        ("stop", "停止摄像头"),
        ("reconnect", "重新连接"),
        ("settings", "设置"),
        ("quit", "退出"),
    ] {
        if matches!(id, "settings" | "quit") {
            menu.append(&PredefinedMenuItem::separator())?;
        }
        menu.append(&MenuItem::with_id(id, label, true, None))?;
    }
    Ok(TrayIconBuilder::new()
        .with_icon(crate::icon::tray()?)
        .with_tooltip(TITLE)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?)
}

pub fn menu_command(id: &str) -> Option<IpcCommand> {
    Some(match id {
        "show" => IpcCommand::ShowWindow,
        "settings" => IpcCommand::OpenSettings,
        "start" => IpcCommand::Start,
        "stop" => IpcCommand::Stop,
        "reconnect" => IpcCommand::Reconnect,
        "quit" => IpcCommand::Quit,
        _ => return None,
    })
}

pub fn should_poll_usb(state: &PipelineState, wanted: bool, auto_reconnect: bool) -> bool {
    wanted && auto_reconnect && matches!(state, PipelineState::Stopped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cambridge_core::Resolution;

    #[test]
    fn usb_polling_skipped_while_running_or_stopped_without_intent() {
        let running = PipelineState::Running {
            device_label: "test".into(),
            camera_id: "0".into(),
            resolution: Resolution::new(1920, 1080),
        };
        assert!(!should_poll_usb(&running, true, true));
        assert!(!should_poll_usb(&PipelineState::Starting, true, true));
        assert!(!should_poll_usb(&PipelineState::Stopped, false, true));
        assert!(!should_poll_usb(&PipelineState::Stopped, true, false));
        assert!(should_poll_usb(&PipelineState::Stopped, true, true));
    }

    #[test]
    fn menu_ids_map_to_expected_commands() {
        assert_eq!(menu_command("show"), Some(IpcCommand::ShowWindow));
        assert_eq!(menu_command("settings"), Some(IpcCommand::OpenSettings));
        assert_eq!(menu_command("start"), Some(IpcCommand::Start));
        assert_eq!(menu_command("stop"), Some(IpcCommand::Stop));
        assert_eq!(menu_command("reconnect"), Some(IpcCommand::Reconnect));
        assert_eq!(menu_command("quit"), Some(IpcCommand::Quit));
        assert_eq!(menu_command("unknown"), None);
    }
}
