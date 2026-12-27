//! One bounded UTF-8 JSON line in each direction per local pipe connection.
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use cambridge_core::{CamBridgeError, IpcCommand, IpcResponse, Result};
use serde::{Serialize, de::DeserializeOwned};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    },
    System::{
        Pipes::{
            CreateNamedPipeW, DisconnectNamedPipe, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
            PeekNamedPipe,
        },
        Threading::CreateMutexW,
    },
};

use crate::wide;

pub const INSTANCE_NAME: &str = r"Local\CamBridge-SingleInstance-v1";
pub const PIPE_NAME: &str = r"\\.\pipe\CamBridge-IPC-v1";
const LIMIT: usize = 512 * 1024;
const POLL: Duration = Duration::from_millis(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

// windows-sys gates this one declaration behind Win32_System_IO. This workspace
// only uses synchronous handles, so OVERLAPPED is always null.
#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn ConnectNamedPipe(pipe: HANDLE, overlapped: *mut c_void) -> i32;
}

pub struct SingleInstanceGuard {
    _handle: OwnedHandle,
}

impl SingleInstanceGuard {
    pub fn acquire(name: &str) -> Result<Option<Self>> {
        let name = wide(name);
        // SAFETY: Default security, no initial ownership and a terminated name.
        let raw = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: Capture last error before any further Windows calls. The
        // duplicate handle must also close, even when returning None.
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        Ok((!exists).then_some(Self { _handle: handle }))
    }
}

fn create_pipe(name: &str) -> Result<File> {
    let name = wide(name);
    // SAFETY: Synchronous, local-only, single instance. File owns the result.
    let raw = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            LIMIT as u32,
            LIMIT as u32,
            0,
            null(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_handle(raw) })
}

fn connect(name: &str) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(name)
}

fn available(pipe: &File) -> io::Result<usize> {
    let mut bytes = 0;
    // SAFETY: The pipe is live. Request just the count, without copying data.
    if unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut bytes,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes as usize)
}

fn write_line(pipe: &File, value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| CamBridgeError::Ipc(e.to_string()))?;
    bytes.push(b'\n');
    if bytes.len() > LIMIT {
        return Err(CamBridgeError::Ipc("消息超出大小限制".into()));
    }
    let mut writer = BufWriter::new(pipe);
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

fn read_line<T: DeserializeOwned>(mut pipe: &File, cancelled: impl Fn() -> bool) -> Result<T> {
    let mut line = Vec::new();
    let mut buf = [0; 4096];
    while !cancelled() {
        let len = available(pipe)?.min(buf.len());
        if len == 0 {
            thread::sleep(POLL);
            continue;
        }
        // The only reader of this handle consumes at most what was peeked.
        let n = pipe.read(&mut buf[..len])?;
        if n == 0 {
            return Err(CamBridgeError::Ipc("连接已关闭".into()));
        }
        let end = buf[..n].iter().position(|&b| b == b'\n');
        line.extend_from_slice(&buf[..end.unwrap_or(n)]);
        if line.len() >= LIMIT {
            return Err(CamBridgeError::Ipc("消息超出大小限制".into()));
        }
        if end.is_some() {
            return serde_json::from_slice(&line).map_err(|e| CamBridgeError::Ipc(e.to_string()));
        }
    }
    Err(CamBridgeError::Ipc("等待消息超时".into()))
}

pub struct IpcServer {
    name: String,
    stopped: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl IpcServer {
    pub fn start(handler: impl FnMut(IpcCommand) -> IpcResponse + Send + 'static) -> Result<Self> {
        Self::start_with_name(PIPE_NAME, handler)
    }

    /// Runs the handler serially. Queue expensive work on the application thread.
    pub fn start_with_name(
        name: &str,
        mut handler: impl FnMut(IpcCommand) -> IpcResponse + Send + 'static,
    ) -> Result<Self> {
        let pipe = create_pipe(name)?;
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let worker = thread::Builder::new()
            .name("cambridge-ipc".into())
            .spawn(move || {
                let raw = pipe.as_raw_handle();
                while !stop.load(Acquire) {
                    // SAFETY: Synchronous handle, exclusively owned by this thread.
                    let connected = unsafe { ConnectNamedPipe(raw, null_mut()) } != 0
                        || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                    if connected && !stop.load(Acquire) {
                        let start = Instant::now();
                        if let Ok(cmd) = read_line(&pipe, || {
                            stop.load(Acquire) || start.elapsed() >= REQUEST_TIMEOUT
                        }) && !stop.load(Acquire)
                            && write_line(&pipe, &handler(cmd)).is_ok()
                        {
                            // Disconnect discards unread data. Let the client close after
                            // reading, with a deadline instead of an unbounded FlushFileBuffers.
                            let sent = Instant::now();
                            while sent.elapsed() < REQUEST_TIMEOUT && available(&pipe).is_ok() {
                                if stop.load(Acquire) && sent.elapsed() >= Duration::from_millis(25)
                                {
                                    break;
                                }
                                thread::sleep(POLL);
                            }
                        }
                    }
                    // SAFETY: No outstanding reads/writes. Reuse the same handle on the next accept.
                    unsafe {
                        DisconnectNamedPipe(raw);
                    }
                }
            })?;
        Ok(Self {
            name: name.into(),
            stopped,
            worker: Some(worker),
        })
    }

    pub fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.stopped.store(true, Release);
            // Wake a blocking accept. A connected but idle peer is covered by read_line's flag.
            drop(connect(&self.name));
            let _ = worker.join();
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn send_ipc_command(cmd: &IpcCommand, timeout: Duration) -> Result<IpcResponse> {
    send_ipc_command_named(PIPE_NAME, cmd, timeout)
}

pub fn send_ipc_command_named(
    name: &str,
    cmd: &IpcCommand,
    timeout: Duration,
) -> Result<IpcResponse> {
    let start = Instant::now();
    let pipe = loop {
        match connect(name) {
            Ok(pipe) => break pipe,
            Err(e)
                if matches!(
                    e.raw_os_error().map(|c| c as u32),
                    Some(ERROR_PIPE_BUSY | ERROR_FILE_NOT_FOUND)
                ) =>
            {
                if start.elapsed() >= timeout {
                    return Err(CamBridgeError::Ipc(
                        "未找到运行中的 CamBridge 实例，或实例正忙".into(),
                    ));
                }
                thread::sleep(POLL.min(timeout.saturating_sub(start.elapsed())));
            }
            Err(e) => return Err(e.into()),
        }
    };
    write_line(&pipe, cmd)?;
    read_line(&pipe, || start.elapsed() >= timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutex_releases_after_last_guard() {
        let name = format!(r"Local\CamBridge-test-{}", std::process::id());
        let guard = SingleInstanceGuard::acquire(&name).unwrap().unwrap();
        assert!(SingleInstanceGuard::acquire(&name).unwrap().is_none());
        drop(guard);
        assert!(SingleInstanceGuard::acquire(&name).unwrap().is_some());
    }

    #[test]
    fn pipe_roundtrip_and_shutdown() {
        let name = format!(r"\\.\pipe\CamBridge-test-{}", std::process::id());
        let mut server =
            IpcServer::start_with_name(&name, |cmd| IpcResponse::ok(format!("收到 {cmd:?}")))
                .unwrap();
        for cmd in [
            IpcCommand::Start,
            IpcCommand::Status,
            IpcCommand::Stop,
            IpcCommand::Quit,
        ] {
            let reply = send_ipc_command_named(&name, &cmd, Duration::from_secs(1)).unwrap();
            assert!(reply.ok);
            assert_eq!(reply.message, format!("收到 {cmd:?}"));
        }
        thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        server.stop();
        assert!(start.elapsed() < Duration::from_millis(100));
        assert!(connect(&name).is_err());
    }

    #[test]
    fn client_timeout_covers_response_and_server_recovers() {
        let name = format!(r"\\.\pipe\CamBridge-slow-{}", std::process::id());
        let server = IpcServer::start_with_name(&name, |cmd| {
            if cmd == IpcCommand::Start {
                thread::sleep(Duration::from_millis(80));
            }
            IpcResponse::ok("ok")
        })
        .unwrap();
        let result = send_ipc_command_named(&name, &IpcCommand::Start, Duration::from_millis(20));
        assert!(matches!(result, Err(CamBridgeError::Ipc(_))));
        assert!(
            send_ipc_command_named(&name, &IpcCommand::Status, Duration::from_secs(1))
                .unwrap()
                .ok
        );
        drop(server);
    }

    #[test]
    fn stalled_peer_cannot_prevent_shutdown() {
        let name = format!(r"\\.\pipe\CamBridge-idle-{}", std::process::id());
        let server = IpcServer::start_with_name(&name, |_| unreachable!()).unwrap();
        let mut client = connect(&name).unwrap();
        client.write_all(b"{").unwrap();
        thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        drop(server);
        assert!(start.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn daemon_commands_and_large_logs_roundtrip() {
        use cambridge_core::{
            AndroidDevice, AppConfig, DeviceState, LogEntry, LogLevel, Rotation, TransformConfig,
        };

        let name = format!(r"\\.\pipe\CamBridge-daemon-cmds-{}", std::process::id());
        let server = IpcServer::start_with_name(&name, |cmd| match cmd {
            IpcCommand::ApplyConfig { config, reconnect } => {
                IpcResponse::ok(format!("cfg:{}:{}", config.width, reconnect))
            }
            IpcCommand::UpdateTransform { transform } => {
                IpcResponse::ok(format!("rot:{}", transform.rotation.degrees()))
            }
            IpcCommand::SetPreview { enabled } => IpcResponse::ok(format!("preview:{enabled}")),
            IpcCommand::ListDevices => {
                let mut r = IpcResponse::ok("devices");
                r.devices = Some(vec![AndroidDevice {
                    serial: "ABC123".into(),
                    model: Some("Pixel".into()),
                    product: None,
                    transport_id: None,
                    state: DeviceState::Device,
                }]);
                r
            }
            IpcCommand::GetLogs => {
                let mut r = IpcResponse::ok("logs");
                // Exceed the old 64 KiB limit to verify 512 KiB transport.
                r.logs = Some(
                    (0..256)
                        .map(|i| LogEntry {
                            timestamp_ms: i,
                            level: LogLevel::Info,
                            message: format!("{i:03} {}", "x".repeat(320)),
                        })
                        .collect(),
                );
                r
            }
            other => IpcResponse::err(format!("unexpected {other:?}")),
        })
        .unwrap();

        let cfg = AppConfig {
            width: 1280,
            height: 720,
            ..Default::default()
        };
        let r = send_ipc_command_named(
            &name,
            &IpcCommand::ApplyConfig {
                config: Box::new(cfg),
                reconnect: true,
            },
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(r.ok);
        assert_eq!(r.message, "cfg:1280:true");

        let r = send_ipc_command_named(
            &name,
            &IpcCommand::UpdateTransform {
                transform: TransformConfig {
                    mirror_horizontal: true,
                    rotation: Rotation::Deg180,
                    ..Default::default()
                },
            },
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(r.ok);
        assert_eq!(r.message, "rot:180");

        let r = send_ipc_command_named(
            &name,
            &IpcCommand::SetPreview { enabled: true },
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(r.ok);
        assert_eq!(r.message, "preview:true");

        let r = send_ipc_command_named(&name, &IpcCommand::ListDevices, Duration::from_secs(1))
            .unwrap();
        assert!(r.ok);
        assert_eq!(r.devices.unwrap()[0].serial, "ABC123");

        let r =
            send_ipc_command_named(&name, &IpcCommand::GetLogs, Duration::from_secs(1)).unwrap();
        assert!(r.ok);
        let logs = r.logs.unwrap();
        assert_eq!(logs.len(), 256);
        assert!(serde_json::to_vec(&logs).unwrap().len() > 64 * 1024);

        drop(server);
    }
}
