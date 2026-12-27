use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use cambridge_core::{AppConfig, CamBridgeError, DecoderBackend, Result};

#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub adb: PathBuf,
    pub scrcpy_server: PathBuf,
    pub scrcpy_version: String,
    pub ffmpeg: PathBuf,
}

pub(crate) fn hidden_command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    cmd
}

// Killing a Scoop shim may leave the actual child alive with our pipes open.
// Resolve only simple path-only shims; wrappers with extra arguments are distinct tools.
fn resolve_shim(path: PathBuf) -> PathBuf {
    if path.extension().is_some_and(|ext| ext == "exe")
        && let Ok(shim) = std::fs::read_to_string(path.with_extension("shim"))
        && let Some(target) = shim
            .trim()
            .strip_prefix("path = \"")
            .and_then(|s| s.strip_suffix('"'))
        && Path::new(target).is_absolute()
        && Path::new(target).is_file()
    {
        return target.into();
    }
    path
}

fn find(explicit: Option<&Path>, var: &str, file: &str, scoop: &str) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    candidates.extend(explicit.map(PathBuf::from));
    candidates.extend(env::var_os(var).map(PathBuf::from));
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path).filter(|dir| !dir.as_os_str().is_empty()) {
            candidates.push(dir.join(file));
            if file == "scrcpy-server" && dir.join("scrcpy.exe").is_file() {
                candidates.push(resolve_shim(dir.join("scrcpy.exe")).with_file_name(file));
            }
        }
    }
    candidates.push(Path::new(r"D:\Scoop\apps").join(scoop));
    if let Some(home) = env::var_os("USERPROFILE") {
        candidates.push(PathBuf::from(home).join(r"scoop\apps").join(scoop));
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .map(resolve_shim)
        .ok_or_else(|| CamBridgeError::ToolNotFound {
            tool: file.into(),
            hint: format!("Set {var} to the full file path or add its directory to PATH"),
        })
}

pub fn find_adb(cfg: &AppConfig) -> Result<PathBuf> {
    find(
        cfg.adb_path.as_deref(),
        "ADB",
        "adb.exe",
        r"adb\current\platform-tools\adb.exe",
    )
}

pub fn find_scrcpy_server(cfg: &AppConfig) -> Result<PathBuf> {
    find(
        cfg.scrcpy_server_path.as_deref(),
        "SCRCPY_SERVER_PATH",
        "scrcpy-server",
        r"scrcpy\current\scrcpy-server",
    )
}

pub fn find_ffmpeg(cfg: &AppConfig) -> Result<PathBuf> {
    find(
        cfg.ffmpeg_path.as_deref(),
        "FFMPEG",
        "ffmpeg.exe",
        r"ffmpeg\current\bin\ffmpeg.exe",
    )
}

fn parse_version(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if words.next()? != "scrcpy" {
            return None;
        }
        let version = words.next()?;
        (version.contains('.') && version.split('.').all(|part| part.parse::<u32>().is_ok()))
            .then(|| version.to_owned())
    })
}

pub fn detect_version(server: &Path) -> String {
    detect_version_cancellable(server, None)
}

pub fn detect_version_cancellable(server: &Path, cancel: Option<&AtomicBool>) -> String {
    let exe = server.with_file_name("scrcpy.exe");
    if exe.is_file()
        && let Ok((stdout, stderr)) = crate::adb::run_piped(
            hidden_command(&exe).arg("--version"),
            Duration::from_secs(3),
            cancel,
        )
        && let Some(version) = parse_version(&stdout).or_else(|| parse_version(&stderr))
    {
        return version;
    }
    "5.2".into()
}

pub fn discover_tools(cfg: &AppConfig) -> Result<ToolPaths> {
    discover_tools_cancellable(cfg, None)
}

pub(crate) fn discover_tools_cancellable(
    cfg: &AppConfig,
    cancel: Option<&AtomicBool>,
) -> Result<ToolPaths> {
    let adb = find_adb(cfg)?;
    let scrcpy_server = find_scrcpy_server(cfg)?;
    let ffmpeg = match cfg.decoder_backend {
        DecoderBackend::Ffmpeg => find_ffmpeg(cfg)?,
        DecoderBackend::Auto | DecoderBackend::MediaFoundation => {
            find_ffmpeg(cfg).unwrap_or_default()
        }
    };
    Ok(ToolPaths {
        adb,
        scrcpy_version: detect_version_cancellable(&scrcpy_server, cancel),
        scrcpy_server,
        ffmpeg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_banner() {
        assert_eq!(
            parse_version("scrcpy 5.2 <url>\r\nDependencies:").as_deref(),
            Some("5.2")
        );
        assert_eq!(
            parse_version("info\nscrcpy 5.2.1").as_deref(),
            Some("5.2.1")
        );
        assert_eq!(parse_version("scrcpy 5.2;bad"), None);
        assert_eq!(parse_version("libavcodec 63.0"), None);
    }
}
