//! scrcpy 5.2 video socket framing. All integers on the wire are big-endian.
use std::io::{self, Read};

use cambridge_core::{CamBridgeError::Protocol, Result};

pub const DEVICE_NAME_LEN: usize = 64;
pub const PACKET_HEADER_SIZE: usize = 12;
pub const PACKET_MAX_SIZE: usize = 64 * 1024 * 1024;
pub const CODEC_ID_H264: u32 = 0x6832_3634;
pub const CODEC_ID_H265: u32 = 0x6832_3635;
pub const CODEC_ID_AV1: u32 = 0x0061_7631;
pub const FLAG_CONFIG: u64 = 1 << 62;
pub const FLAG_KEY_FRAME: u64 = 1 << 61;
pub const PTS_MASK: u64 = (1 << 61) - 1;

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
