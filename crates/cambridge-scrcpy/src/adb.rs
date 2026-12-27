use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use cambridge_core::{AndroidDevice, CamBridgeError, DeviceState, Result};

use crate::tools::hidden_command;

mod runner;
pub(crate) use runner::{ChildPipe, check_cancel, run_cancellable, run_piped};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const TCPIP_TIMEOUT: Duration = Duration::from_secs(6);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_WIRELESS_PORT: u16 = 5555;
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

    /// Query the device's non-loopback Wi-Fi IPv4 address via `ip route`,
    /// falling back to `ip -f inet addr show wlan0`.
    pub fn get_wifi_ip(&self, serial: &str) -> Result<String> {
        let route_err = match run_cancellable(
            self.device(serial).args(["shell", "ip", "route"]),
            COMMAND_TIMEOUT,
            None,
        ) {
            Ok(out) => {
                if let Some(ip) = parse_wifi_ipv4(&out) {
                    return Ok(ip);
                }
                None
            }
            Err(e) => Some(e),
        };

        let addr_err = match run_cancellable(
            self.device(serial)
                .args(["shell", "ip", "-f", "inet", "addr", "show", "wlan0"]),
            COMMAND_TIMEOUT,
            None,
        ) {
            Ok(out) => {
                if let Some(ip) = parse_wifi_ipv4(&out) {
                    return Ok(ip);
                }
                None
            }
            Err(e) => Some(e),
        };

        let detail = match (route_err, addr_err) {
            (Some(e1), Some(e2)) => format!("ip route: {e1}; wlan0: {e2}"),
            (Some(e), None) => format!("ip route: {e}; no IPv4 found on wlan0"),
            (None, Some(e)) => format!("no IPv4 in ip route; wlan0: {e}"),
            (None, None) => "no non-loopback IPv4 found (ensure phone is on Wi-Fi)".into(),
        };
        Err(CamBridgeError::Adb(format!(
            "failed to read Wi-Fi IP for {serial}: {detail}"
        )))
    }

    /// Restart `adbd` on the device to listen on TCP `port` (e.g. 5555).
    pub fn enable_tcpip(&self, serial: &str, port: u16) -> Result<()> {
        if port == 0 {
            return Err(CamBridgeError::InvalidConfig(
                "TCP/IP port must be between 1 and 65535".into(),
            ));
        }
        run_cancellable(
            self.device(serial).args(["tcpip", &port.to_string()]),
            TCPIP_TIMEOUT,
            None,
        )?;
        Ok(())
    }

    /// Connect ADB to a wireless target (`<ip>` or `<host_or_ip>:<port>`).
    /// Returns the normalized `<host>:<port>` address on success.
    pub fn connect_wireless(&self, target: &str) -> Result<String> {
        let addr = validate_wireless_target(target)?;
        let (stdout, stderr) = run_piped(
            hidden_command(&self.adb_path).args(["connect", &addr]),
            TCPIP_TIMEOUT,
            None,
        )?;
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim())
            .trim()
            .to_owned();
        let lower = combined.to_ascii_lowercase();
        if ["failed", "cannot connect", "unable to connect", "refused"]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return Err(CamBridgeError::Adb(format!(
                "adb connect {addr}: {combined}"
            )));
        }
        if lower.contains("already connected") || lower.contains("connected") {
            return Ok(addr);
        }
        Err(CamBridgeError::Adb(format!(
            "adb connect {addr}: unexpected response: {combined}"
        )))
    }

    /// Disconnect a wireless ADB target (`<ip>` or `<host_or_ip>:<port>`).
    pub fn disconnect_wireless(&self, target: &str) -> Result<()> {
        let addr = validate_wireless_target(target)?;
        run_cancellable(
            hidden_command(&self.adb_path).args(["disconnect", &addr]),
            COMMAND_TIMEOUT,
            None,
        )?;
        Ok(())
    }

    /// Read the USB-connected device's Wi-Fi IP, switch `adbd` to TCP/IP mode
    /// on `port`, wait for restart, and connect wirelessly (retrying once if
    /// connection is refused while `adbd` is still coming up).
    pub fn enable_wireless_from_usb(&self, serial: &str, port: u16) -> Result<String> {
        let ip = self.get_wifi_ip(serial)?;
        self.enable_tcpip(serial, port)?;
        std::thread::sleep(Duration::from_millis(800));
        let target = format!("{ip}:{port}");
        match self.connect_wireless(&target) {
            Ok(addr) => Ok(addr),
            Err(e) if e.to_string().to_ascii_lowercase().contains("refused") => {
                std::thread::sleep(Duration::from_millis(600));
                self.connect_wireless(&target)
            }
            Err(e) => Err(e),
        }
    }
}

fn parse_valid_ipv4(token: &str) -> Option<String> {
    let ip = token.parse::<Ipv4Addr>().ok()?;
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
}

fn find_ipv4_in_line(line: &str) -> Option<String> {
    let mut tokens = line.split_whitespace();
    while let Some(tok) = tokens.next() {
        if tok == "src"
            && let Some(val) = tokens.next()
            && let Some(ip) = parse_valid_ipv4(val)
        {
            return Some(ip);
        }
        if tok == "inet"
            && let Some(val) = tokens.next()
        {
            let addr = val.split_once('/').map_or(val, |(ip, _)| ip);
            if let Some(ip) = parse_valid_ipv4(addr) {
                return Some(ip);
            }
        }
    }
    None
}

/// Extract a non-loopback IPv4 address from Android `ip route` or
/// `ip -f inet addr show wlan0` output, preferring `wlan*` lines.
pub fn parse_wifi_ipv4(text: &str) -> Option<String> {
    text.lines()
        .filter(|line| line.contains("wlan"))
        .find_map(find_ipv4_in_line)
        .or_else(|| text.lines().find_map(find_ipv4_in_line))
}

/// Validate and normalize a wireless ADB target (`<ip>` or `<host_or_ip>:<port>`).
/// Defaults to port `5555` when omitted and rejects whitespace or shell metacharacters.
pub fn validate_wireless_target(target: &str) -> Result<String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(CamBridgeError::InvalidConfig(
            "wireless ADB address must not be empty".into(),
        ));
    }
    if trimmed
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(CamBridgeError::InvalidConfig(format!(
            "wireless ADB address must not contain whitespace: '{trimmed}'"
        )));
    }
    let (host, port) = match trimmed.split_once(':') {
        Some((h, p)) => {
            if p.contains(':') {
                return Err(CamBridgeError::InvalidConfig(format!(
                    "invalid wireless ADB address '{trimmed}': multiple colons"
                )));
            }
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(CamBridgeError::InvalidConfig(format!(
                    "invalid wireless ADB port in '{trimmed}'"
                )));
            }
            let port: u16 = p.parse().map_err(|_| {
                CamBridgeError::InvalidConfig(format!(
                    "wireless ADB port out of range in '{trimmed}'"
                ))
            })?;
            if port == 0 {
                return Err(CamBridgeError::InvalidConfig(format!(
                    "wireless ADB port must be between 1 and 65535 in '{trimmed}'"
                )));
            }
            (h, port)
        }
        None => (trimmed, DEFAULT_WIRELESS_PORT),
    };
    let valid_host = !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.starts_with('-')
        && !host.contains("..")
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    if !valid_host {
        return Err(CamBridgeError::InvalidConfig(format!(
            "invalid wireless ADB host in '{trimmed}'"
        )));
    }
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') && host.parse::<Ipv4Addr>().is_err() {
        return Err(CamBridgeError::InvalidConfig(format!(
            "invalid IPv4 address in '{trimmed}'"
        )));
    }
    Ok(format!("{host}:{port}"))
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

    #[test]
    fn parse_wifi_ipv4_from_ip_route_and_addr_show() {
        let ip_route = "\
default via 192.168.1.1 dev wlan0 proto dhcp src 192.168.1.50 metric 600\r\n\
127.0.0.0/8 dev lo proto kernel scope link src 127.0.0.1\r\n\
192.168.1.0/24 dev wlan0 proto kernel scope link src 192.168.1.50\r\n";
        assert_eq!(parse_wifi_ipv4(ip_route).as_deref(), Some("192.168.1.50"));

        let route_prefers_wlan = "\
10.0.0.0/8 dev tun0 proto kernel scope link src 10.8.0.2\n\
127.0.0.0/8 dev lo src 127.0.0.1\n\
192.168.50.0/24 dev wlan0 proto kernel scope link src 192.168.50.17\n";
        assert_eq!(
            parse_wifi_ipv4(route_prefers_wlan).as_deref(),
            Some("192.168.50.17")
        );

        let addr_show = "\
18: wlan0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc mq state UP qlen 3000\r\n\
    inet 127.0.0.1/8 scope host lo\r\n\
    inet 192.168.2.104/24 brd 192.168.2.255 scope global wlan0\r\n\
       valid_lft forever preferred_lft forever\r\n";
        assert_eq!(parse_wifi_ipv4(addr_show).as_deref(), Some("192.168.2.104"));

        let only_loopback = "\
127.0.0.0/8 dev lo scope link src 127.0.0.1\n\
    inet 127.0.0.1/8 scope host lo\n\
    inet 0.0.0.0/0 scope global\n";
        assert_eq!(parse_wifi_ipv4(only_loopback), None);
        assert_eq!(parse_wifi_ipv4(""), None);
    }

    #[test]
    fn validate_wireless_target_normalizes_and_rejects_bad_inputs() {
        assert_eq!(
            validate_wireless_target("192.168.1.50").unwrap(),
            "192.168.1.50:5555"
        );
        assert_eq!(
            validate_wireless_target("  192.168.1.50  ").unwrap(),
            "192.168.1.50:5555"
        );
        assert_eq!(
            validate_wireless_target("192.168.1.50:5556").unwrap(),
            "192.168.1.50:5556"
        );
        assert_eq!(
            validate_wireless_target("pixel.local:37123").unwrap(),
            "pixel.local:37123"
        );
        assert_eq!(
            validate_wireless_target("phone-01.lan").unwrap(),
            "phone-01.lan:5555"
        );

        for invalid in [
            "",
            "   ",
            "192.168.1.50:",
            "192.168.1.50:0",
            "192.168.1.50:65536",
            "192.168.1.50:abc",
            "192.168.1.50:+5555",
            "192.168.1.50:5555:6666",
            "999.168.1.50",
            "192.168.1",
            "192.168.1.50;rm -rf /",
            "192.168.1.50:5555 && calc",
            "192.168.1.50|id",
            "$(whoami):5555",
            "`id`:5555",
            "192.168.1.50 5555",
            "phone\nname:5555",
            "-badhost:5555",
            ".badhost:5555",
            "bad..host:5555",
        ] {
            assert!(
                validate_wireless_target(invalid).is_err(),
                "expected rejection for {invalid:?}"
            );
        }
    }
}
