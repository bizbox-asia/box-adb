//! Video/audio packet readers for the mirror sockets.

use std::io::{self, Read};

use box_proto::{AudioPacket, VideoPacket};


pub(crate) fn read_video_packet<R: Read>(stream: &mut R) -> io::Result<VideoPacket> {
    let mut hdr = [0u8; 21];
    stream.read_exact(&mut hdr)?;
    let (width, height, pts_us, is_config, is_keyframe, len) =
        VideoPacket::decode_header(&hdr)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok(VideoPacket {
        width,
        height,
        pts_us,
        is_config,
        is_keyframe,
        payload,
    })
}

pub(crate) fn read_audio_packet<R: Read>(stream: &mut R) -> io::Result<AudioPacket> {
    let mut hdr = [0u8; 21];
    stream.read_exact(&mut hdr)?;
    let (sample_rate, channels, pts_us, len) = AudioPacket::decode_header(&hdr)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok(AudioPacket {
        sample_rate,
        channels,
        pts_us,
        payload,
    })
}
