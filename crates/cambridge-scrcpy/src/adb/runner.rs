use std::io::{self, Read};
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use cambridge_core::{CamBridgeError, Result};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;

const LIMIT: usize = 1024 * 1024;

// A wrapper can leave descendants holding the write end. Never wait for EOF
// from those processes. After the owned child exits, drain just the bytes
// already in the pipe and close our handle.
pub(crate) struct ChildPipe<'a, P> {
    pipe: P,
    finished: &'a AtomicBool,
    final_bytes: Option<usize>,
}

impl<'a, P: AsRawHandle> ChildPipe<'a, P> {
    pub(crate) fn new(pipe: P, finished: &'a AtomicBool) -> Self {
        Self {
            pipe,
            finished,
            final_bytes: None,
        }
    }

    fn available(&self) -> io::Result<usize> {
        let mut available = 0;
        // SAFETY: This thread owns the only reader. The count pointer is valid
        // and no data buffer is requested.
        if unsafe {
            PeekNamedPipe(
                self.pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::BrokenPipe {
                return Ok(0);
            }
            return Err(err);
        }
        Ok(available as usize)
    }
}

impl<P: Read + AsRawHandle> Read for ChildPipe<'_, P> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some(remaining) = self.final_bytes {
                let len = buf.len().min(remaining);
                if len == 0 {
                    return Ok(0);
                }
                let n = self.pipe.read(&mut buf[..len])?;
                self.final_bytes = Some(remaining - n);
                return Ok(n);
            }
            let done = self.finished.load(Ordering::Acquire);
            let available = self.available()?;
            if done {
                self.final_bytes = Some(available);
            } else if available > 0 {
                let len = buf.len().min(available);
                return self.pipe.read(&mut buf[..len]);
            } else {
                thread::park_timeout(Duration::from_millis(10));
            }
        }
    }
}

fn drain(pipe: impl Read + AsRawHandle, finished: &AtomicBool) -> io::Result<Vec<u8>> {
    let mut pipe = ChildPipe::new(pipe, finished);
    let mut retained = Vec::new();
    pipe.by_ref()
        .take(LIMIT as u64)
        .read_to_end(&mut retained)?;
    io::copy(&mut pipe, &mut io::sink())?;
    Ok(retained)
}

pub(crate) fn check_cancel(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(CamBridgeError::Adb("operation cancelled".into()));
    }
    Ok(())
}

fn wait(child: &mut Child, timeout: Duration, cancel: Option<&AtomicBool>) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        check_cancel(cancel)?;
        if start.elapsed() >= timeout {
            return Err(CamBridgeError::Adb(format!(
                "command timed out after {timeout:?}"
            )));
        }
        thread::sleep(Duration::from_millis(25));
    }
}

pub(crate) fn run_cancellable(
    cmd: &mut Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    run_piped(cmd, timeout, cancel).map(|(stdout, _)| stdout)
}

// Keep stderr separate: adb daemon messages must never be parsed as devices,
// while scrcpy may print its version or camera list on either stream.
pub(crate) fn run_piped(
    cmd: &mut Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<(String, String)> {
    check_cancel(cancel)?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| CamBridgeError::Adb(format!("launch failed: {e}")))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let finished = AtomicBool::new(false);
    thread::scope(|scope| {
        let out = thread::Builder::new().spawn_scoped(scope, || drain(stdout, &finished));
        let err = thread::Builder::new().spawn_scoped(scope, || drain(stderr, &finished));
        let status = if out.is_ok() && err.is_ok() {
            wait(&mut child, timeout, cancel)
        } else {
            Err(CamBridgeError::Adb("could not start pipe readers".into()))
        };
        if status.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        finished.store(true, Ordering::Release);
        for reader in [&out, &err].into_iter().flatten() {
            reader.thread().unpark();
        }
        // The scope joins both readers even on timeout, cancellation or spawn failure.
        let status = status?;
        let decode = |bytes: thread::Result<io::Result<Vec<u8>>>| -> Result<String> {
            let bytes = bytes.map_err(|_| CamBridgeError::Adb("pipe reader panicked".into()))??;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        let stdout = decode(out?.join())?;
        let stderr = decode(err?.join())?;
        if !status.success() {
            return Err(CamBridgeError::Adb(format!(
                "{status}: {} {}",
                stderr.trim(),
                stdout.trim()
            )));
        }
        Ok((stdout, stderr))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::hidden_command;

    #[test]
    fn times_out_owned_child_and_skips_cancelled_launch() {
        let mut sleeper = hidden_command("powershell.exe".as_ref());
        sleeper.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 5",
        ]);
        let start = Instant::now();
        let result = run_cancellable(&mut sleeper, Duration::from_millis(100), None);
        assert!(matches!(result, Err(CamBridgeError::Adb(msg)) if msg.contains("timed out")));
        assert!(start.elapsed() < Duration::from_secs(2));
        let cancelled = AtomicBool::new(true);
        let result = run_cancellable(
            &mut Command::new("missing-command"),
            Duration::ZERO,
            Some(&cancelled),
        );
        assert!(matches!(result, Err(CamBridgeError::Adb(msg)) if msg.contains("cancelled")));
    }

    #[test]
    fn drains_both_pipes_past_retention_limit() {
        let mut cmd = hidden_command("powershell.exe".as_ref());
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::Out.Write('a' * 1100000); [Console]::Error.Write('b' * 1100000)",
        ]);
        let (out, err) = run_piped(&mut cmd, Duration::from_secs(12), None).unwrap();
        assert_eq!(out.len(), LIMIT);
        assert_eq!(err.len(), LIMIT);
        assert!(out.bytes().all(|b| b == b'a'));
        assert!(err.bytes().all(|b| b == b'b'));
    }
}
