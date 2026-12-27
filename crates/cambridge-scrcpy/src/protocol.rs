//! scrcpy 5.2 video, audio, and control socket framing. All integers on the wire are big-endian.
use std::io::{self, Read};

use cambridge_core::{CamBridgeError::Protocol, Result};

pub const DEVICE_NAME_LEN: usize = 64;
pub const PACKET_HEADER_SIZE: usize = 12;
pub const PACKET_MAX_SIZE: usize = 64 * 1024 * 1024;
pub const AUDIO_PACKET_MAX_SIZE: usize = 1024 * 1024;
pub const CODEC_ID_H264: u32 = 0x6832_3634;
pub const CODEC_ID_H265: u32 = 0x6832_3635;
pub const CODEC_ID_AV1: u32 = 0x0061_7631;
pub const CODEC_ID_RAW: u32 = 0x0072_6177;
pub const FLAG_CONFIG: u64 = 1 << 62;
pub const FLAG_KEY_FRAME: u64 = 1 << 61;
pub const PTS_MASK: u64 = (1 << 61) - 1;

pub const TYPE_CAMERA_SET_TORCH: u8 = 18;
pub const TYPE_CAMERA_ZOOM_IN: u8 = 19;
pub const TYPE_CAMERA_ZOOM_OUT: u8 = 20;

/// Encode a scrcpy v5.2 live torch toggle control message.
pub fn encode_set_torch(enabled: bool) -> [u8; 2] {
    [TYPE_CAMERA_SET_TORCH, u8::from(enabled)]
}

/// Encode a scrcpy v5.2 live camera zoom-in control message.
pub fn encode_zoom_in() -> [u8; 1] {
    [TYPE_CAMERA_ZOOM_IN]
}

/// Encode a scrcpy v5.2 live camera zoom-out control message.
pub fn encode_zoom_out() -> [u8; 1] {
    [TYPE_CAMERA_ZOOM_OUT]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioHandshake {
    Raw,
    Disabled,
    ConfigError,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AudioPacket {
    pub data: Vec<u8>,
    pub pts_us: u64,
    pub is_config: bool,
}

pub struct ScrcpyAudioDemuxer<R> {
    reader: R,
}

impl<R: Read> ScrcpyAudioDemuxer<R> {
    pub fn new(reader: R) -> Self {
        Self { reader }
    }

    pub fn reader_mut(&mut self) -> &mut R {
        &mut self.reader
    }

    pub fn into_inner(self) -> R {
        self.reader
    }

    fn fill(&mut self, buf: &mut [u8], what: &str) -> Result<()> {
        self.reader.read_exact(buf).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => Protocol(format!("truncated audio {what}")),
            _ => e.into(),
        })
    }

    /// Read the 4-byte big-endian codec ID from the scrcpy v5.2 audio socket.
    ///
    /// Unlike video, the audio socket has no device name and no session packet.
    pub fn handshake(&mut self) -> Result<AudioHandshake> {
        let mut codec = [0; 4];
        self.fill(&mut codec, "codec ID")?;
        let codec_id = u32::from_be_bytes(codec);
        match codec_id {
            CODEC_ID_RAW => Ok(AudioHandshake::Raw),
            0 => Ok(AudioHandshake::Disabled),
            1 => Ok(AudioHandshake::ConfigError),
            _ => Err(Protocol(format!(
                "unsupported audio codec ID {codec_id:#x}"
            ))),
        }
    }

    /// Read the next audio media packet (12-byte header + raw PCM payload).
    pub fn next_packet(&mut self) -> Result<Option<AudioPacket>> {
        let mut header = [0; PACKET_HEADER_SIZE];
        loop {
            match self.reader.read(&mut header[..1]) {
                Ok(0) => return Ok(None),
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
        self.fill(&mut header[1..], "packet header")?;
        let flags = u64::from_be_bytes(header[..8].try_into().unwrap());
        let len = u32::from_be_bytes(header[8..].try_into().unwrap()) as usize;
        if !(1..=AUDIO_PACKET_MAX_SIZE).contains(&len) {
            return Err(Protocol(format!("invalid audio packet length {len}")));
        }
        let mut data = vec![0; len];
        self.fill(&mut data, "packet payload")?;
        Ok(Some(AudioPacket {
            data,
            pts_us: flags & PTS_MASK,
            is_config: flags & FLAG_CONFIG != 0,
        }))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct VideoStreamInfo {
    pub device_name: String,
    pub codec_id: u32,
    pub width: u32,
    pub height: u32,
    pub client_resized: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct VideoPacket {
    pub data: Vec<u8>,
    pub pts_us: u64,
    pub is_config: bool,
    pub is_keyframe: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DemuxEvent {
    SessionChanged {
        width: u32,
        height: u32,
        client_resized: bool,
    },
    Packet(VideoPacket),
}

pub struct ScrcpyVideoDemuxer<R> {
    reader: R,
}

fn session(header: &[u8; PACKET_HEADER_SIZE]) -> Result<(u32, u32, bool)> {
    if header[0] & 0x80 == 0 {
        return Err(Protocol("missing initial video session header".into()));
    }
    let width = u32::from_be_bytes(header[4..8].try_into().unwrap());
    let height = u32::from_be_bytes(header[8..].try_into().unwrap());
    if width == 0 || height == 0 {
        return Err(Protocol(format!("invalid session size {width}x{height}")));
    }
    Ok((width, height, header[3] & 1 != 0))
}

impl<R: Read> ScrcpyVideoDemuxer<R> {
    pub fn new(reader: R) -> Self {
        Self { reader }
    }

    fn fill(&mut self, buf: &mut [u8], what: &str) -> Result<()> {
        self.reader.read_exact(buf).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => Protocol(format!("truncated {what}")),
            _ => e.into(),
        })
    }

    pub fn handshake(&mut self, read_dummy_byte: bool) -> Result<VideoStreamInfo> {
        if read_dummy_byte {
            let mut dummy = [0];
            self.fill(&mut dummy, "forward dummy byte")?;
            if dummy[0] != 0 {
                return Err(Protocol("invalid forward dummy byte".into()));
            }
        }
        let mut name = [0; DEVICE_NAME_LEN];
        self.fill(&mut name, "device name")?;
        let device_name = String::from_utf8_lossy(&name)
            .trim_end_matches('\0')
            .to_owned();
        let mut codec = [0; 4];
        self.fill(&mut codec, "codec ID")?;
        let codec_id = u32::from_be_bytes(codec);
        match codec_id {
            CODEC_ID_H264 | CODEC_ID_H265 | CODEC_ID_AV1 => {}
            0 => return Err(Protocol("video stream disabled".into())),
            1 => return Err(Protocol("device configuration error".into())),
            _ => return Err(Protocol(format!("unsupported codec ID {codec_id:#x}"))),
        }
        let mut header = [0; PACKET_HEADER_SIZE];
        self.fill(&mut header, "initial session header")?;
        let (width, height, client_resized) = session(&header)?;
        Ok(VideoStreamInfo {
            device_name,
            codec_id,
            width,
            height,
            client_resized,
        })
    }

    pub fn next_event(&mut self) -> Result<Option<DemuxEvent>> {
        let mut header = [0; PACKET_HEADER_SIZE];
        // EOF is normal only between complete packets.
        loop {
            match self.reader.read(&mut header[..1]) {
                Ok(0) => return Ok(None),
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
        self.fill(&mut header[1..], "packet header")?;
        if header[0] & 0x80 != 0 {
            let (width, height, client_resized) = session(&header)?;
            return Ok(Some(DemuxEvent::SessionChanged {
                width,
                height,
                client_resized,
            }));
        }
        let flags = u64::from_be_bytes(header[..8].try_into().unwrap());
        let len = u32::from_be_bytes(header[8..].try_into().unwrap()) as usize;
        if !(1..=PACKET_MAX_SIZE).contains(&len) {
            return Err(Protocol(format!("invalid packet length {len}")));
        }
        let mut data = vec![0; len];
        self.fill(&mut data, "packet payload")?;
        Ok(Some(DemuxEvent::Packet(VideoPacket {
            data,
            pts_us: flags & PTS_MASK,
            is_config: flags & FLAG_CONFIG != 0,
            is_keyframe: flags & FLAG_KEY_FRAME != 0,
        })))
    }
}

/// Retains Annex-B parameter sets for H.264 or H.265 until replaced.
#[derive(Default)]
pub struct H264ConfigMerger {
    config: Vec<u8>,
    sent_initial_config: bool,
}

impl H264ConfigMerger {
    pub fn merge(&mut self, packet: VideoPacket) -> Option<Vec<u8>> {
        if packet.is_config {
            self.config = packet.data;
            self.sent_initial_config = false;
            return None;
        }
        if (packet.is_keyframe || !self.sent_initial_config) && !self.config.is_empty() {
            self.sent_initial_config = true;
            let mut data = Vec::with_capacity(self.config.len() + packet.data.len());
            data.extend_from_slice(&self.config);
            data.extend_from_slice(&packet.data);
            Some(data)
        } else {
            Some(packet.data)
        }
    }
}
