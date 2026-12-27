use cambridge_core::{Nv12Frame, Resolution, Result, VirtualCameraSink};
use cambridge_vcam::{ObsVirtualCamera, TestPatternGenerator};
use clap::Parser;
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

#[derive(Parser)]
#[command(about = "Publish an animated test pattern to OBS Virtual Camera")]
struct Args {
    #[arg(long, default_value_t = 1920)]
    width: u32,
    #[arg(long, default_value_t = 1080)]
    height: u32,
    #[arg(long, default_value_t = 30)]
    fps: u32,
    /// Run until Ctrl+C when set to 0.
    #[arg(long, default_value_t = 15)]
    seconds: u64,
}

static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn handle_control(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        STOP.store(true, Ordering::Relaxed);
        1
    } else {
        0
    }
}

fn run() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let Args {
        width,
        height,
        fps,
        seconds,
    } = Args::parse();
    // SAFETY: The callback accesses only a process-lifetime atomic.
    if unsafe { SetConsoleCtrlHandler(Some(handle_control), 1) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let mut camera = ObsVirtualCamera::open(Resolution::new(width, height), fps)?;
    let mut pattern = TestPatternGenerator::new(width, height);
    let mut frame = Nv12Frame::new_zeroed(width, height, 0, 0)?;
    tracing::info!("OBS Virtual Camera {width}x{height} @ {fps} fps");
    let start = Instant::now();
    let mut frames = 0;
    let mut tick = 0u64;
    let mut last_report = Duration::ZERO;
    let rate = u64::from(fps);
    while !STOP.load(Ordering::Relaxed) {
        let elapsed = start.elapsed();
        if seconds != 0 && elapsed.as_secs() >= seconds {
            break;
        }
        let deadline =
            Duration::from_secs(tick / rate) + Duration::from_secs(1) * (tick % rate) as u32 / fps;
        if elapsed < deadline {
            thread::sleep((deadline - elapsed).min(Duration::from_millis(50)));
            continue;
        }
        pattern.render(frames, elapsed, &mut frame)?;
        camera.write_nv12(&frame)?;
        frames += 1;
        // Advance on the original clock, skipping missed ticks after stalls.
        tick = (tick + 1).max((elapsed.as_nanos() * rate as u128 / 1_000_000_000) as u64 + 1);
        let now = start.elapsed();
        if now - last_report >= Duration::from_secs(1) {
            tracing::info!(
                "{frames} frames written, {:.2} fps",
                frames as f64 / now.as_secs_f64()
            );
            last_report = now;
        }
    }
    camera.close();
    tracing::info!(
        "Stopped after {frames} frames, {:.2} fps",
        frames as f64 / start.elapsed().as_secs_f64()
    );
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
