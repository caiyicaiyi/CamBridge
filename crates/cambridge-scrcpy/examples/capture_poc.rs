use std::time::{Duration, Instant};

use cambridge_core::{AppConfig, CamBridgeError, CaptureSession, DecoderBackend, Result};
use cambridge_scrcpy::{
    AdbClient, CaptureOptions, ScrcpyCaptureSession, find_adb, list_audio_output_devices,
    list_cameras,
};
use clap::{Parser, ValueEnum};

#[derive(Clone, Copy, ValueEnum)]
enum DecoderArg {
    Auto,
    Mf,
    Ffmpeg,
}

impl From<DecoderArg> for DecoderBackend {
    fn from(value: DecoderArg) -> Self {
        match value {
            DecoderArg::Auto => DecoderBackend::Auto,
            DecoderArg::Mf => DecoderBackend::MediaFoundation,
            DecoderArg::Ffmpeg => DecoderBackend::Ffmpeg,
        }
    }
}

#[derive(Parser)]
#[command(about = "Probe Android Camera2 over ADB without displaying or saving frames")]
struct Args {
    #[arg(long)]
    serial: Option<String>,
    #[arg(long, default_value = "0")]
    camera_id: String,
    #[arg(long, default_value_t = 1920)]
    width: u32,
    #[arg(long, default_value_t = 1080)]
    height: u32,
    #[arg(long, default_value_t = 30)]
    fps: u32,
    #[arg(long, default_value_t = 16_000_000)]
    bitrate: u32,
    #[arg(long, default_value_t = 10)]
    seconds: u64,
    #[arg(long, value_enum, default_value_t = DecoderArg::Auto)]
    decoder: DecoderArg,
    #[arg(long, default_value_t = 1.0)]
    zoom: f32,
    #[arg(long)]
    torch: bool,
    #[arg(long)]
    audio: bool,
    #[arg(long)]
    high_speed: bool,
    #[arg(long)]
    list_devices: bool,
    #[arg(long)]
    list_cameras: bool,
    #[arg(long)]
    list_audio_devices: bool,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args = Args::parse();
    let config = AppConfig {
        device_serial: args.serial,
        camera_id: args.camera_id,
        width: args.width,
        height: args.height,
        fps: args.fps,
        bitrate: args.bitrate,
        audio: args.audio,
        decoder_backend: args.decoder.into(),
        camera_zoom: args.zoom,
        camera_torch: args.torch,
        camera_high_speed: args.high_speed,
        ..AppConfig::default()
    };
    if args.list_audio_devices {
        for dev in list_audio_output_devices()? {
            println!("{}  [{}]", dev.display_label(), dev.id);
        }
        if !args.list_devices && !args.list_cameras {
            return Ok(());
        }
    }
    if args.list_devices {
        for device in AdbClient::new(find_adb(&config)?).list_devices()? {
            println!("{}  {:?}", device.display_label(), device.state);
        }
        if !args.list_cameras {
            return Ok(());
        }
    }
    let options = CaptureOptions::from_config(&config)?;
    if args.list_cameras {
        let adb = AdbClient::new(&options.tool_paths.adb);
        let device = adb.select_device(options.serial.as_deref())?;
        for cam in list_cameras(&adb, &options.tool_paths, &device.serial)? {
            let sizes = cam
                .supported_sizes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            println!(
                "{} fps={:?} zoom={}\n  {}",
                cam.display_label(),
                cam.supported_fps,
                cam.zoom_range.as_deref().unwrap_or("-"),
                sizes.join(", ")
            );
        }
        return Ok(());
    }
    let mut session = ScrcpyCaptureSession::start(options)?;
    println!(
        "Connected to {} (decoder={})",
        session.device_name(),
        session.active_decoder_name()
    );
    let stats = session.stats();
    let start = Instant::now();
    let duration = Duration::from_secs(args.seconds);
    let mut last = start;
    let mut decoded = 0;
    let mut sample = None;
    while start.elapsed() < duration {
        let timeout = duration
            .saturating_sub(start.elapsed())
            .min(Duration::from_millis(200));
        if let Some(frame) = session.next_frame(timeout)? {
            sample = Some(frame);
        }
        if last.elapsed() >= Duration::from_secs(1) || start.elapsed() >= duration {
            let snapshot = stats.snapshot();
            let fps = (snapshot.frames_decoded - decoded) as f64 / last.elapsed().as_secs_f64();
            last = Instant::now();
            decoded = snapshot.frames_decoded;
            let luma = sample.take().map_or_else(
                || "-".to_owned(),
                |frame| {
                    let y = frame.y_plane();
                    let average =
                        y.iter().map(|&v| u64::from(v)).sum::<u64>() as f64 / y.len() as f64;
                    format!("{average:.2}")
                },
            );
            println!(
                "{:.1}s {}x{} packets={} decoded={decoded} fps={fps:.2} dropped={} avg_Y={luma}",
                start.elapsed().as_secs_f32(),
                snapshot.current_width,
                snapshot.current_height,
                snapshot.packets_received,
                snapshot.frames_dropped
            );
        }
    }
    session.stop();
    if stats.snapshot().frames_decoded == 0 {
        return Err(CamBridgeError::Decoder(
            "no frames decoded during capture".into(),
        ));
    }
    Ok(())
}
