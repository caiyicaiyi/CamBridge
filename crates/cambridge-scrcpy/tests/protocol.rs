use cambridge_core::CamBridgeError;
use cambridge_scrcpy::protocol::*;

fn session(width: u32, height: u32, resized: bool) -> Vec<u8> {
    let mut bytes = vec![0x80, 0, 0, u8::from(resized)];
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes
}

fn hello(forward: bool, codec: u32) -> Vec<u8> {
    let mut bytes = vec![0; usize::from(forward)];
    let mut name = [0; 64];
    name[..5].copy_from_slice(b"test\xff");
    bytes.extend(name);
    bytes.extend(codec.to_be_bytes());
    bytes.extend(session(640, 480, true));
    bytes
}

fn media(flags: u64, data: &[u8]) -> Vec<u8> {
    let mut bytes = flags.to_be_bytes().to_vec();
    bytes.extend((data.len() as u32).to_be_bytes());
    bytes.extend(data);
    bytes
}

#[test]
fn reverse_and_forward_handshakes() {
    for forward in [false, true] {
        for codec_id in [CODEC_ID_H264, CODEC_ID_H265, CODEC_ID_AV1] {
            let bytes = hello(forward, codec_id);
            let mut d = ScrcpyVideoDemuxer::new(&bytes[..]);
            assert_eq!(
                d.handshake(forward).unwrap(),
                VideoStreamInfo {
                    device_name: "test\u{fffd}".into(),
                    codec_id,
                    width: 640,
                    height: 480,
                    client_resized: true,
                }
            );
            assert_eq!(d.next_event().unwrap(), None);
        }
    }
}

#[test]
fn media_and_resolution_changes() {
    let mut bytes = hello(false, CODEC_ID_H264);
    bytes.extend(media(0x4000_0000_0000_0000, &[1, 2, 3]));
    bytes.extend(media(0x3fff_ffff_ffff_ffff, &[4, 5]));
    bytes.extend(session(480, 640, false));
    bytes.extend(media(42, &[6]));
    let mut d = ScrcpyVideoDemuxer::new(&bytes[..]);
    d.handshake(false).unwrap();
    let packet = |data, pts_us, is_config, is_keyframe| {
        Some(DemuxEvent::Packet(VideoPacket {
            data,
            pts_us,
            is_config,
            is_keyframe,
        }))
    };
    assert_eq!(
        d.next_event().unwrap(),
        packet(vec![1, 2, 3], 0, true, false)
    );
    assert_eq!(
        d.next_event().unwrap(),
        packet(vec![4, 5], PTS_MASK, false, true)
    );
    assert_eq!(
        d.next_event().unwrap(),
        Some(DemuxEvent::SessionChanged {
            width: 480,
            height: 640,
            client_resized: false
        })
    );
    assert_eq!(d.next_event().unwrap(), packet(vec![6], 42, false, false));
    assert_eq!(d.next_event().unwrap(), None);
}

#[test]
fn handshake_errors() {
    for (codec, reason) in [
        (0, "disabled"),
        (1, "configuration"),
        (u32::MAX, "unsupported"),
    ] {
        let bytes = hello(false, codec);
        assert!(
            matches!(ScrcpyVideoDemuxer::new(&bytes[..]).handshake(false),Err(CamBridgeError::Protocol(s)) if s.contains(reason))
        );
    }
    let mut bytes = hello(true, CODEC_ID_H264);
    for n in 0..bytes.len() {
        assert!(matches!(
            ScrcpyVideoDemuxer::new(&bytes[..n]).handshake(true),
            Err(CamBridgeError::Protocol(_))
        ));
    }
    bytes[69] = 0;
    assert!(ScrcpyVideoDemuxer::new(&bytes[..]).handshake(true).is_err());
    bytes[69] = 0x80;
    bytes[0] = 42;
    assert!(ScrcpyVideoDemuxer::new(&bytes[..]).handshake(true).is_err());
}

#[test]
fn invalid_lengths_and_sizes() {
    for len in [0, (PACKET_MAX_SIZE + 1) as u32, u32::MAX] {
        let mut bytes = vec![0; 8];
        bytes.extend(len.to_be_bytes());
        assert!(
            matches!(ScrcpyVideoDemuxer::new(&bytes[..]).next_event(), Err(CamBridgeError::Protocol(s)) if s.contains("length"))
        );
    }
    for bytes in [session(0, 720, true), session(1280, 0, false)] {
        assert!(matches!(
            ScrcpyVideoDemuxer::new(&bytes[..]).next_event(),
            Err(CamBridgeError::Protocol(_))
        ));
    }
}

#[test]
fn truncated_header_or_payload_is_not_clean_eof() {
    let bytes = media(7, &[1, 2, 3, 4]);
    for n in 1..bytes.len() {
        assert!(
            matches!(ScrcpyVideoDemuxer::new(&bytes[..n]).next_event(),Err(CamBridgeError::Protocol(s)) if s.contains("truncated"))
        );
    }
}

#[test]
fn prepend_latest_config_to_first_packet_and_every_keyframe() {
    let mut merger = H264ConfigMerger::default();
    let mut merge = |data: &[u8], is_config, is_keyframe| {
        merger.merge(VideoPacket {
            data: data.to_vec(),
            pts_us: 0,
            is_config,
            is_keyframe,
        })
    };
    assert_eq!(merge(&[0], false, true), Some(vec![0]));
    assert_eq!(merge(&[1, 2], true, false), None);
    assert_eq!(merge(&[3], false, false), Some(vec![1, 2, 3]));
    assert_eq!(merge(&[4], false, false), Some(vec![4]));
    assert_eq!(merge(&[5], false, true), Some(vec![1, 2, 5]));
    assert_eq!(merge(&[6], true, false), None);
    assert_eq!(merge(&[7], false, true), Some(vec![6, 7]));
}

#[test]
fn audio_demuxer_raw_packets_and_graceful_disable() {
    let mut raw_stream = CODEC_ID_RAW.to_be_bytes().to_vec();
    raw_stream.extend(media(1234, &[0x11, 0x22, 0x33, 0x44]));
    raw_stream.extend(media(FLAG_CONFIG | 5678, &[0xAA, 0xBB]));
    let mut demux = ScrcpyAudioDemuxer::new(&raw_stream[..]);
    assert_eq!(demux.handshake().unwrap(), AudioHandshake::Raw);
    assert_eq!(
        demux.next_packet().unwrap(),
        Some(AudioPacket {
            data: vec![0x11, 0x22, 0x33, 0x44],
            pts_us: 1234,
            is_config: false,
        })
    );
    assert_eq!(
        demux.next_packet().unwrap(),
        Some(AudioPacket {
            data: vec![0xAA, 0xBB],
            pts_us: 5678,
            is_config: true,
        })
    );
    assert_eq!(demux.next_packet().unwrap(), None);

    assert_eq!(
        ScrcpyAudioDemuxer::new(&0u32.to_be_bytes()[..])
            .handshake()
            .unwrap(),
        AudioHandshake::Disabled
    );
    assert_eq!(
        ScrcpyAudioDemuxer::new(&1u32.to_be_bytes()[..])
            .handshake()
            .unwrap(),
        AudioHandshake::ConfigError
    );
    assert!(matches!(
        ScrcpyAudioDemuxer::new(&CODEC_ID_H264.to_be_bytes()[..]).handshake(),
        Err(CamBridgeError::Protocol(s)) if s.contains("unsupported")
    ));
}

#[test]
fn control_message_encoding() {
    assert_eq!(encode_set_torch(true), [18, 1]);
    assert_eq!(encode_set_torch(false), [18, 0]);
    assert_eq!(encode_zoom_in(), [19]);
    assert_eq!(encode_zoom_out(), [20]);
}
