use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use cambridge_core::{CamBridgeError, CameraFacing, CameraInfo, CameraSize, Result};

use crate::adb::{AdbClient, ChildPipe, RemoteServer, SERVER_TIMEOUT, run_piped};
use crate::{CaptureOptions, ToolPaths};

fn size(s: &str) -> Option<CameraSize> {
    let (w, h) = s.trim().split_once('x')?;
    let width = w.parse().ok()?;
    let height = h.parse().ok()?;
    (width > 0 && height > 0).then_some(CameraSize { width, height })
}

fn camera(summary: &str) -> Option<CameraInfo> {
    let id = summary.split_whitespace().next()?.to_owned();
    let fields = summary
        .split_once('(')
        .map_or("", |(_, s)| s.trim_end_matches(')'));
    let facing = match fields.split(',').next()?.trim() {
        "back" => CameraFacing::Back,
        "front" => CameraFacing::Front,
        "external" => CameraFacing::External,
        _ => CameraFacing::Unknown,
    };
    let supported_fps = fields
        .split_once("fps={")
        .and_then(|(_, fps)| fps.split_once('}'))
        .map(|(list, _)| {
            list.split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default();
    Some(CameraInfo {
        id,
        facing,
        active_array_size: fields.split(',').find_map(size),
        supported_fps,
        supported_sizes: vec![],
        zoom_range: fields
            .split_once("zoom-range=")
            .map(|(_, s)| s.trim().into()),
    })
}

pub fn parse_cameras(text: &str) -> Vec<CameraInfo> {
    let mut cameras = Vec::new();
    let mut high_speed = false;
    for line in text.lines().map(str::trim) {
        if let Some((_, summary)) = line.split_once("--camera-id=") {
            high_speed = false;
            cameras.extend(camera(summary));
        } else if line.contains("--camera-high-speed") {
            // Those sizes require a different capture mode.
            high_speed = true;
        } else if !high_speed
            && let Some(cam) = cameras.last_mut()
            && let Some(res) = line.split_whitespace().find_map(size)
            && !cam.supported_sizes.contains(&res)
        {
            cam.supported_sizes.push(res);
        }
    }
    cameras
}

// adb shell joins its arguments before running the device shell. Only pass
// literal tokens for user-supplied values, including opaque Camera2 IDs.
fn shell_value(value: &str) -> String {
    if value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn server_command(adb: &AdbClient, tools: &ToolPaths, serial: &str, remote: &str) -> Command {
    let mut cmd = adb.device(serial);
    cmd.arg("shell")
        .arg(format!("CLASSPATH={remote}"))
        .args(["app_process", "/", "com.genymobile.scrcpy.Server"])
        .arg(shell_value(&tools.scrcpy_version));
    cmd
}

pub fn list_cameras(adb: &AdbClient, tools: &ToolPaths, serial: &str) -> Result<Vec<CameraInfo>> {
    list_cameras_cancellable(adb, tools, serial, None)
}

pub fn list_cameras_cancellable(
    adb: &AdbClient,
    tools: &ToolPaths,
    serial: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<CameraInfo>> {
    let remote = adb.push_server(serial, &tools.scrcpy_server, cancel)?;
    let (stdout, stderr) = run_piped(
        server_command(adb, tools, serial, remote.path()).args([
            "log_level=info",
            "list_cameras=true",
            "list_camera_sizes=true",
            "cleanup=true",
        ]),
        SERVER_TIMEOUT,
        cancel,
    )
    .map_err(|e| match e {
        CamBridgeError::Adb(message) if is_camera_error(&message) => server_error(&message),
        other => other,
    })?;
    remote.started();
    let text = format!("{stdout}\n{stderr}");
    let cameras = parse_cameras(&text);
    if cameras.is_empty() && text.lines().any(is_camera_error) {
        return Err(server_error(text.trim()));
    }
    Ok(cameras)
}

fn is_camera_error(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "permission denied",
        "permission denial",
        "securityexception",
        "camera_in_use",
        "cameras_in_use",
        "camera_disabled",
        "camera is being used",
        "camera is in use",
        "camera is busy",
        "camera busy",
        "cameraaccessexception",
        "failed to open camera",
        "could not open camera",
    ]
    .iter()
    .any(|s| lower.contains(s))
}

fn server_error(message: &str) -> CamBridgeError {
    if is_camera_error(message) {
        CamBridgeError::CameraBusy(format!(
            "{message} (close other camera apps and check camera access)"
        ))
    } else {
        CamBridgeError::Adb(format!("scrcpy-server: {message}"))
    }
}

#[derive(Clone, Default)]
pub(crate) struct Diagnostics(Arc<Mutex<Option<String>>>);

impl Diagnostics {
    fn read(&self, pipe: impl Read) {
        let mut reader = BufReader::new(pipe);
        loop {
            // Split excessively long lines so even an unterminated log is bounded.
            let mut line = String::new();
            if !matches!(reader.by_ref().take(64 * 1024).read_line(&mut line), Ok(n) if n > 0) {
                break;
            }
            let line = line.trim_end();
            tracing::info!(target: "scrcpy_server", "{line}");
            if is_camera_error(line) || line.contains("ERROR") || line.contains("Exception") {
                let mut error = self.0.lock().unwrap_or_else(|e| e.into_inner());
                if error.is_none() || is_camera_error(line) {
                    *error = Some(line.to_owned());
                }
            }
        }
    }

    pub(crate) fn error(&self) -> Option<CamBridgeError> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            .map(server_error)
    }
}

pub struct ScrcpyServerProcess {
    child: Child,
    finished: Arc<AtomicBool>,
    readers: Vec<JoinHandle<()>>,
    pub(crate) diagnostics: Diagnostics,
}

fn server_args(opts: &CaptureOptions, scid: u32, forward: bool) -> Vec<String> {
    let mut args = vec![
        format!("scid={scid:08x}"),
        "log_level=info".to_owned(),
        "video=true".to_owned(),
        "control=true".to_owned(),
        "clipboard_autosync=false".to_owned(),
        "video_source=camera".to_owned(),
        format!("camera_id={}", shell_value(&opts.camera_id)),
        format!("camera_size={}x{}", opts.width, opts.height),
        format!("camera_fps={}", opts.fps),
        format!("video_bit_rate={}", opts.bitrate),
        "video_codec=h264".to_owned(),
        "cleanup=true".to_owned(),
    ];
    if opts.audio {
        args.push("audio=true".to_owned());
        args.push("audio_source=mic".to_owned());
        args.push("audio_codec=raw".to_owned());
    } else {
        args.push("audio=false".to_owned());
    }
    if (opts.camera_zoom - 1.0).abs() > 0.005 {
        args.push(format!("camera_zoom={:.2}", opts.camera_zoom));
    }
    if opts.camera_torch {
        args.push("camera_torch=true".to_owned());
    }
    if opts.camera_high_speed {
        args.push("camera_high_speed=true".to_owned());
    }
    if forward {
        args.push("tunnel_forward=true".to_owned());
    }
    args
}

impl ScrcpyServerProcess {
    pub fn spawn(
        adb: &AdbClient,
        serial: &str,
        opts: &CaptureOptions,
        scid: u32,
        forward: bool,
        remote: &RemoteServer<'_>,
    ) -> Result<Self> {
        let mut cmd = server_command(adb, &opts.tool_paths, serial, remote.path());
        cmd.args(server_args(opts, scid, forward));
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut server = Self {
            child,
            finished: Arc::default(),
            readers: vec![],
            diagnostics: Diagnostics::default(),
        };
        let stdout = server.child.stdout.take().unwrap();
        let stderr = server.child.stderr.take().unwrap();
        let log = server.diagnostics.clone();
        let finished = server.finished.clone();
        server.readers.push(
            thread::Builder::new().spawn(move || log.read(ChildPipe::new(stdout, &finished)))?,
        );
        let log = server.diagnostics.clone();
        let finished = server.finished.clone();
        server.readers.push(
            thread::Builder::new().spawn(move || log.read(ChildPipe::new(stderr, &finished)))?,
        );
        Ok(server)
    }

    pub(crate) fn check_running(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait()? {
            self.join();
            return Err(self
                .diagnostics
                .error()
                .unwrap_or_else(|| server_error(&format!("exited early ({status})"))));
        }
        if let Some(e @ CamBridgeError::CameraBusy(_)) = self.diagnostics.error() {
            return Err(e);
        }
        Ok(())
    }

    fn join(&mut self) {
        self.finished.store(true, Ordering::Release);
        for reader in self.readers.drain(..) {
            reader.thread().unpark();
            let _ = reader.join();
        }
    }
}

impl Drop for ScrcpyServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_invocation_pushes_launches_and_cleans_only_its_own_jar() {
        let dir = std::env::temp_dir().join(format!("cambridge-jar-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let script = dir.join("adb.cmd");
        let log = dir.join("calls");
        std::fs::write(
            &script,
            r#"@echo off
echo %*>>"%~dp0calls"
if "%~3"=="push" exit /b 0
if "%~4"=="rm" exit /b 0
exit /b 1
"#,
        )
        .unwrap();
        let adb = AdbClient::new(&script);
        let tools = ToolPaths {
            adb: adb.adb_path.clone(),
            scrcpy_server: "scrcpy-server".into(),
            scrcpy_version: "5.2".into(),
            ffmpeg: "ffmpeg".into(),
        };
        for _ in 0..2 {
            assert!(list_cameras(&adb, &tools, "test").is_err());
        }
        let calls = std::fs::read_to_string(&log).unwrap().replace('"', "");
        std::fs::remove_file(log).unwrap();
        std::fs::remove_file(script).unwrap();
        std::fs::remove_dir(dir).unwrap();
        let lines: Vec<_> = calls.lines().map(str::trim).collect();
        assert_eq!(lines.len(), 6, "{calls}");
        assert_ne!(lines[0], lines[3]);
        for [push, launch, cleanup] in lines.as_chunks::<3>().0 {
            let path = push.strip_prefix("-s test push scrcpy-server ").unwrap();
            assert!(
                path.starts_with("/data/local/tmp/cambridge-scrcpy-") && path.ends_with(".jar")
            );
            assert!(launch.starts_with(&format!("-s test shell CLASSPATH={path} app_process ")));
            assert_eq!(*cleanup, format!("-s test shell rm -f {path}"));
        }
    }

    #[test]
    fn camera_modes() {
        let cameras = parse_cameras(
            "[server] INFO: List of cameras:\r\n
    --camera-id=0    (back, 4624x3472, fps={10, 15, 24, 30}, zoom-range=[1, 10])
        1920x1080
        1280x720
      High speed capture (--camera-high-speed):
        640x480 (fps={120, 240})
    --camera-id=2a    (front, 2048x1536, fps={30})
        1280x720
    --camera-id=usb    (external)
    --camera-id=4    (unknown)",
        );
        assert_eq!(cameras.len(), 4);
        assert_eq!(
            cameras[0],
            CameraInfo {
                id: "0".into(),
                facing: CameraFacing::Back,
                active_array_size: size("4624x3472"),
                supported_fps: vec![10, 15, 24, 30],
                supported_sizes: vec![size("1920x1080").unwrap(), size("1280x720").unwrap()],
                zoom_range: Some("[1, 10]".into()),
            }
        );
        assert_eq!(cameras[1].id, "2a");
        assert_eq!(cameras[1].facing, CameraFacing::Front);
        assert_eq!(cameras[1].supported_sizes.len(), 1);
        assert_eq!(cameras[2].facing, CameraFacing::External);
        assert_eq!(cameras[3].facing, CameraFacing::Unknown);
        assert_eq!(cameras[3].active_array_size, None);
        assert!(parse_cameras("(none)").is_empty());
    }

    #[test]
    fn detect_busy_and_permission_failures() {
        for msg in [
            "CameraAccessException: CAMERA_IN_USE",
            "java.lang.SecurityException: Permission Denial",
        ] {
            let log = Diagnostics::default();
            log.read(msg.as_bytes());
            assert!(matches!(log.error(), Some(CamBridgeError::CameraBusy(_))));
        }
    }

    #[test]
    fn quote_shell_arguments() {
        assert_eq!(shell_value("camera-2"), "camera-2");
        assert_eq!(shell_value("a'; echo b"), "'a'\\''; echo b'");
    }

    #[test]
    fn server_args_include_camera_hardware_controls() {
        let base_opts = |zoom: f32, torch: bool, high_speed: bool, audio: bool| CaptureOptions {
            serial: None,
            camera_id: "0".into(),
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate: 16_000_000,
            codec: "h264".into(),
            audio,
            audio_output_device: None,
            audio_gain: 1.0,
            audio_muted: false,
            decoder_backend: cambridge_core::DecoderBackend::Auto,
            hardware_decode: false,
            camera_zoom: zoom,
            camera_torch: torch,
            camera_high_speed: high_speed,
            tool_paths: ToolPaths {
                adb: "adb".into(),
                scrcpy_server: "scrcpy-server".into(),
                scrcpy_version: "5.2".into(),
                ffmpeg: "ffmpeg".into(),
            },
        };

        let defaults = server_args(&base_opts(1.0, false, false, false), 0x1234, false);
        assert!(defaults.contains(&"control=true".to_owned()));
        assert!(defaults.contains(&"clipboard_autosync=false".to_owned()));
        assert!(defaults.contains(&"audio=false".to_owned()));
        assert!(!defaults.contains(&"audio=true".to_owned()));
        assert!(!defaults.contains(&"audio_source=mic".to_owned()));
        assert!(!defaults.contains(&"audio_codec=raw".to_owned()));
        assert!(!defaults.iter().any(|a| a.starts_with("camera_zoom=")));
        assert!(!defaults.contains(&"camera_torch=true".to_owned()));
        assert!(!defaults.contains(&"camera_high_speed=true".to_owned()));
        assert!(!defaults.contains(&"tunnel_forward=true".to_owned()));

        let near_default = server_args(&base_opts(1.004, false, false, false), 0x1234, false);
        assert!(!near_default.iter().any(|a| a.starts_with("camera_zoom=")));

        let wide = server_args(&base_opts(0.65, true, false, true), 0x1234, true);
        assert!(wide.contains(&"control=true".to_owned()));
        assert!(wide.contains(&"clipboard_autosync=false".to_owned()));
        assert!(wide.contains(&"audio=true".to_owned()));
        assert!(wide.contains(&"audio_source=mic".to_owned()));
        assert!(wide.contains(&"audio_codec=raw".to_owned()));
        assert!(!wide.contains(&"audio=false".to_owned()));
        assert!(wide.contains(&"camera_zoom=0.65".to_owned()));
        assert!(wide.contains(&"camera_torch=true".to_owned()));
        assert!(!wide.contains(&"camera_high_speed=true".to_owned()));
        assert!(wide.contains(&"tunnel_forward=true".to_owned()));

        let telephoto_hs = server_args(&base_opts(2.5, false, true, false), 0x1234, false);
        assert!(telephoto_hs.contains(&"camera_zoom=2.50".to_owned()));
        assert!(!telephoto_hs.contains(&"camera_torch=true".to_owned()));
        assert!(telephoto_hs.contains(&"camera_high_speed=true".to_owned()));
    }
}
