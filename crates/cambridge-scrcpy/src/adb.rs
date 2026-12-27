use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use cambridge_core::{AndroidDevice, CamBridgeError, DeviceState, Result};

use crate::tools::hidden_command;

mod runner;
pub(crate) use runner::{ChildPipe, check_cancel, run_cancellable, run_piped};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const SERVER_TIMEOUT: Duration = Duration::from_secs(8);

fn remote_path() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        "/data/local/tmp/cambridge-scrcpy-{}-{id:x}.jar",
        std::process::id()
    )
}

/// Remove partial pushes and failed launches until scrcpy takes over cleanup.
pub struct RemoteServer<'a> {
    adb: &'a AdbClient,
    serial: &'a str,
    path: String,
    started: bool,
}

impl RemoteServer<'_> {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn started(mut self) {
        self.started = true;
    }
}

impl Drop for RemoteServer<'_> {
    fn drop(&mut self) {
        if !self.started
            && let Err(e) = run_cancellable(
                self.adb
                    .device(self.serial)
                    .args(["shell", "rm", "-f", &self.path]),
                CLEANUP_TIMEOUT,
                None,
            )
        {
            tracing::warn!("could not remove {}: {e}", self.path);
        }
    }
}

#[derive(Debug, Clone)]
pub struct AdbClient {
    pub adb_path: PathBuf,
}

pub enum TunnelMode {
    Reverse(TcpListener),
    Forward(u16),
}

pub struct AdbTunnel {
    adb: AdbClient,
    serial: String,
    socket_name: String,
    pub(crate) mode: TunnelMode,
}

impl AdbTunnel {
    pub fn is_forward(&self) -> bool {
        matches!(self.mode, TunnelMode::Forward(_))
    }
}

impl Drop for AdbTunnel {
    fn drop(&mut self) {
        let (mode, endpoint) = match self.mode {
            TunnelMode::Reverse(_) => ("reverse", self.socket_name.clone()),
            TunnelMode::Forward(port) => ("forward", format!("tcp:{port}")),
        };
        if let Err(e) = run_cancellable(
            self.adb
                .device(&self.serial)
                .args([mode, "--remove", &endpoint]),
            CLEANUP_TIMEOUT,
            None,
        ) {
            tracing::warn!("could not remove adb {mode} {endpoint}: {e}");
        }
    }
}

impl AdbClient {
    pub fn new(adb_path: impl Into<PathBuf>) -> Self {
        Self {
            adb_path: adb_path.into(),
        }
    }

    pub(crate) fn device(&self, serial: &str) -> Command {
        let mut cmd = hidden_command(&self.adb_path);
        cmd.args(["-s", serial]);
        cmd
    }

    pub fn list_devices(&self) -> Result<Vec<AndroidDevice>> {
        self.list_devices_cancellable(None)
    }

    pub fn list_devices_cancellable(
        &self,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<AndroidDevice>> {
        Ok(parse_devices(&run_cancellable(
            hidden_command(&self.adb_path).args(["devices", "-l"]),
            COMMAND_TIMEOUT,
            cancel,
        )?))
    }

    pub fn select_device(&self, preferred_serial: Option<&str>) -> Result<AndroidDevice> {
        self.select_device_cancellable(preferred_serial, None)
    }

    pub fn select_device_cancellable(
        &self,
        preferred_serial: Option<&str>,
        cancel: Option<&AtomicBool>,
    ) -> Result<AndroidDevice> {
        select(self.list_devices_cancellable(cancel)?, preferred_serial)
    }

    pub fn push_server<'a>(
        &'a self,
        serial: &'a str,
        local_server: &Path,
        cancel: Option<&AtomicBool>,
    ) -> Result<RemoteServer<'a>> {
        check_cancel(cancel)?;
        let remote = RemoteServer {
            adb: self,
            serial,
            path: remote_path(),
            started: false,
        };
        run_cancellable(
            self.device(serial)
                .arg("push")
                .arg(local_server)
                .arg(remote.path()),
            SERVER_TIMEOUT,
            cancel,
        )?;
        Ok(remote)
    }

    pub fn setup_tunnel(&self, serial: &str, scid: u32) -> Result<AdbTunnel> {
        self.setup_tunnel_cancellable(serial, scid, None)
    }

    pub(crate) fn setup_tunnel_cancellable(
        &self,
        serial: &str,
        scid: u32,
        cancel: Option<&AtomicBool>,
    ) -> Result<AdbTunnel> {
        let socket_name = format!("localabstract:scrcpy_{scid:08x}");
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let tcp = format!("tcp:{port}");
        // Never replace an existing binding, even if another process races our bind.
        let mode = match run_cancellable(
            self.device(serial)
                .args(["reverse", "--no-rebind", &socket_name, &tcp]),
            COMMAND_TIMEOUT,
            cancel,
        ) {
            Ok(_) => TunnelMode::Reverse(listener),
            Err(reverse) => {
                check_cancel(cancel)?;
                tracing::info!("adb reverse failed, trying forward: {reverse}");
                drop(listener);
                run_cancellable(
                    self.device(serial)
                        .args(["forward", "--no-rebind", &tcp, &socket_name]),
                    COMMAND_TIMEOUT,
                    cancel,
                )
                .map_err(|forward| {
                    CamBridgeError::Adb(format!("reverse: {reverse}, forward: {forward}"))
                })?;
                TunnelMode::Forward(port)
            }
        };
        Ok(AdbTunnel {
            adb: self.clone(),
            serial: serial.to_owned(),
            socket_name,
            mode,
        })
    }
}

pub fn parse_devices(text: &str) -> Vec<AndroidDevice> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('*') && !line.starts_with("List of devices attached"))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let serial = fields.next()?.to_owned();
            let state = match fields.next()? {
                "device" => DeviceState::Device,
                "unauthorized" => DeviceState::Unauthorized,
                "offline" => DeviceState::Offline,
                _ => DeviceState::Other,
            };
            let field = |prefix: &str| {
                fields
                    .clone()
                    .find_map(|s| s.strip_prefix(prefix))
                    .map(str::to_owned)
            };
            Some(AndroidDevice {
                serial,
                state,
                model: field("model:"),
                product: field("product:"),
                transport_id: field("transport_id:"),
            })
        })
        .collect()
}

fn select(devices: Vec<AndroidDevice>, preferred: Option<&str>) -> Result<AndroidDevice> {
    let candidate = devices
        .into_iter()
        .filter(|d| preferred.is_none_or(|s| s == d.serial))
        .min_by_key(|d| match d.state {
            DeviceState::Device => 0,
            DeviceState::Unauthorized => 1,
            _ => 2,
        });
    match candidate {
        Some(d) if d.state.is_ready() => Ok(d),
        Some(d) if d.state == DeviceState::Unauthorized => {
            Err(CamBridgeError::DeviceUnauthorized(d.serial))
        }
        _ => Err(CamBridgeError::DeviceUnavailable(format!(
            "{}: check USB cable and enable USB debugging",
            preferred.unwrap_or("no online device")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "* daemon started successfully *\r\nList of devices attached\r\n\
        A\tunauthorized transport_id:2\nB offline\nC device usb:1 product:test model:Some_Phone device:t transport_id:12\n\
        D recovery\nE device\n\n";

    #[test]
    fn devices_and_metadata() {
        let devices = parse_devices(LIST);
        assert_eq!(devices.len(), 5);
        assert_eq!(devices[0].state, DeviceState::Unauthorized);
        assert_eq!(devices[1].state, DeviceState::Offline);
        assert_eq!(
            devices[2],
            AndroidDevice {
                serial: "C".into(),
                state: DeviceState::Device,
                model: Some("Some_Phone".into()),
                product: Some("test".into()),
                transport_id: Some("12".into()),
            }
        );
        assert_eq!(devices[3].state, DeviceState::Other);
        assert_eq!(devices[4].model, None);
    }

    #[test]
    fn first_ready_or_explicit_serial() {
        assert_eq!(select(parse_devices(LIST), None).unwrap().serial, "C");
        assert_eq!(select(parse_devices(LIST), Some("E")).unwrap().serial, "E");
        assert!(matches!(
            select(parse_devices(LIST), Some("A")),
            Err(CamBridgeError::DeviceUnauthorized(_))
        ));
        for serial in ["B", "missing"] {
            assert!(matches!(
                select(parse_devices(LIST), Some(serial)),
                Err(CamBridgeError::DeviceUnavailable(_))
            ));
        }
        assert!(select(vec![], None).is_err());
    }
}
