//! Shared binary protocol between host (`adb-remote`) and Android (`device-server`).

pub mod shm;

use std::fmt;

#[cfg(test)]
#[path = "../../../benchmarks/ui.rs"]
mod microbench;

pub const MAGIC: [u8; 4] = *b"P5RM";
pub const VIDEO_MAGIC: [u8; 4] = *b"P5VD";
pub const AUDIO_MAGIC: [u8; 4] = *b"P5AU";
pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    InvalidMagic,
    Truncated,
    Oversized(usize),
    UnknownTag(u8),
    InvalidUtf8,
    InvalidDimensions,
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => write!(f, "invalid frame magic"),
            Self::Truncated => write!(f, "truncated frame"),
            Self::Oversized(n) => write!(f, "oversized frame: {n} bytes"),
            Self::UnknownTag(t) => write!(f, "unknown message tag: {t:#x}"),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 payload"),
            Self::InvalidDimensions => write!(f, "invalid frame dimensions or max_size"),
        }
    }
}

impl std::error::Error for ProtoError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DisplayPowerMode {
    Off = 0,
    On = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TouchAction {
    Down = 0,
    Up = 1,
    Move = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameFormat {
    Jpeg = 0,
    Png = 1,
    Rgba = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioDirection {
    Downlink = 0,
    Uplink = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioCodec {
    Pcm16 = 0,
    Opus = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseAction {
    HoverMove = 0,
    Down = 1,
    Up = 2,
    Move = 3,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlMsg {
    Ping(u64),
    Pong(u64),
    SetDisplayPower(DisplayPowerMode),
    SetClipboard { text: String, paste: bool },
    InjectTouch {
        action: TouchAction,
        pointer_id: u64,
        x: i32,
        y: i32,
    },
    InjectKey { keycode: i32 },
    GetUiTree,
    InjectTouchFast {
        action: TouchAction,
        pointer_id: u64,
        x: i32,
        y: i32,
    },
    InjectKeyFast { keycode: i32 },
    UiTreeData(String),
    InjectScroll {
        x: i32,
        y: i32,
        hscroll: i32,
        vscroll: i32,
    },
    InjectKeyMeta { keycode: i32, metastate: i32 },
    DeviceClipboard { seq: u64, text: String },
    FindUiNode { query: String },
    GetFrame {
        max_size: u16,
        format: FrameFormat,
        quality: u8,
    },
    FrameData {
        width: u16,
        height: u16,
        format: FrameFormat,
        data: Vec<u8>,
    },
    AudioConfig {
        direction: AudioDirection,
        codec: AudioCodec,
        sample_rate: u32,
        channels: u8,
    },
    InjectMouse {
        action: MouseAction,
        buttons: u32,
        x: i32,
        y: i32,
    },
    ExecShell { cmd: String },
    ShellOutput { output: String },
    GetUiTreeBin,
    UiTreeBin(Vec<u8>),
    GetClipboard,
    GetUiSnapshot { refresh: bool },
    UiSnapshot(Vec<u8>),
    OperationError(String),
    Shutdown,
}

impl ControlMsg {
    /// Encode as a length-prefixed frame: `MAGIC (4) | len_be (4) | tag (1) | payload`.
    pub fn encode_frame(&self) -> Result<Vec<u8>, ProtoError> {
        let mut frame = Vec::with_capacity(64);
        frame.extend_from_slice(&MAGIC);
        frame.extend_from_slice(&[0u8; 4]);
        let body = &mut frame;
        match self {
            Self::Ping(seq) => {
                body.push(0x01);
                body.extend_from_slice(&seq.to_be_bytes());
            }
            Self::Pong(seq) => {
                body.push(0x02);
                body.extend_from_slice(&seq.to_be_bytes());
            }
            Self::SetDisplayPower(mode) => {
                body.push(0x03);
                body.push(*mode as u8);
            }
            Self::SetClipboard { text, paste } => {
                body.push(0x04);
                body.push(u8::from(*paste));
                let bytes = text.as_bytes();
                let len = u32::try_from(bytes.len()).map_err(|_| ProtoError::Oversized(bytes.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(bytes);
            }
            Self::InjectTouch {
                action,
                pointer_id,
                x,
                y,
            } => {
                body.push(0x05);
                body.push(*action as u8);
                body.extend_from_slice(&pointer_id.to_be_bytes());
                body.extend_from_slice(&x.to_be_bytes());
                body.extend_from_slice(&y.to_be_bytes());
            }
            Self::InjectKey { keycode } => {
                body.push(0x06);
                body.extend_from_slice(&keycode.to_be_bytes());
            }
            Self::GetUiTree => {
                body.push(0x07);
            }
            Self::InjectTouchFast {
                action,
                pointer_id,
                x,
                y,
            } => {
                body.push(0x08);
                body.push(*action as u8);
                body.extend_from_slice(&pointer_id.to_be_bytes());
                body.extend_from_slice(&x.to_be_bytes());
                body.extend_from_slice(&y.to_be_bytes());
            }
            Self::InjectKeyFast { keycode } => {
                body.push(0x09);
                body.extend_from_slice(&keycode.to_be_bytes());
            }
            Self::UiTreeData(json) => {
                body.push(0x0A);
                let bytes = json.as_bytes();
                let len = u32::try_from(bytes.len()).map_err(|_| ProtoError::Oversized(bytes.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(bytes);
            }
            Self::InjectScroll {
                x,
                y,
                hscroll,
                vscroll,
            } => {
                body.push(0x0B);
                body.extend_from_slice(&x.to_be_bytes());
                body.extend_from_slice(&y.to_be_bytes());
                body.extend_from_slice(&hscroll.to_be_bytes());
                body.extend_from_slice(&vscroll.to_be_bytes());
            }
            Self::InjectKeyMeta { keycode, metastate } => {
                body.push(0x0C);
                body.extend_from_slice(&keycode.to_be_bytes());
                body.extend_from_slice(&metastate.to_be_bytes());
            }
            Self::DeviceClipboard { seq, text } => {
                body.push(0x0D);
                body.extend_from_slice(&seq.to_be_bytes());
                let bytes = text.as_bytes();
                let len = u32::try_from(bytes.len()).map_err(|_| ProtoError::Oversized(bytes.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(bytes);
            }
            Self::FindUiNode { query } => {
                body.push(0x0E);
                let bytes = query.as_bytes();
                let len = u32::try_from(bytes.len()).map_err(|_| ProtoError::Oversized(bytes.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(bytes);
            }
            Self::GetFrame {
                max_size,
                format,
                quality,
            } => {
                body.push(0x0F);
                body.extend_from_slice(&max_size.to_be_bytes());
                body.push(*format as u8);
                body.push(*quality);
            }
            Self::FrameData {
                width,
                height,
                format,
                data,
            } => {
                body.push(0x10);
                body.extend_from_slice(&width.to_be_bytes());
                body.extend_from_slice(&height.to_be_bytes());
                body.push(*format as u8);
                let len = u32::try_from(data.len()).map_err(|_| ProtoError::Oversized(data.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(data);
            }
            Self::AudioConfig {
                direction,
                codec,
                sample_rate,
                channels,
            } => {
                body.push(0x11);
                body.push(*direction as u8);
                body.push(*codec as u8);
                body.extend_from_slice(&sample_rate.to_be_bytes());
                body.push(*channels);
            }
            Self::InjectMouse {
                action,
                buttons,
                x,
                y,
            } => {
                body.push(0x12);
                body.push(*action as u8);
                body.extend_from_slice(&buttons.to_be_bytes());
                body.extend_from_slice(&x.to_be_bytes());
                body.extend_from_slice(&y.to_be_bytes());
            }
            Self::ExecShell { cmd } => {
                body.push(0x13);
                let bytes = cmd.as_bytes();
                let len = u32::try_from(bytes.len()).map_err(|_| ProtoError::Oversized(bytes.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(bytes);
            }
            Self::ShellOutput { output } => {
                body.push(0x14);
                let bytes = output.as_bytes();
                let len = u32::try_from(bytes.len()).map_err(|_| ProtoError::Oversized(bytes.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(bytes);
            }
            Self::GetUiTreeBin => {
                body.push(0x15);
            }
            Self::UiTreeBin(data) => {
                body.push(0x16);
                let len = u32::try_from(data.len()).map_err(|_| ProtoError::Oversized(data.len()))?;
                body.extend_from_slice(&len.to_be_bytes());
                body.extend_from_slice(data);
            }
            Self::GetClipboard => {
                body.push(0x17);
            }
            Self::GetUiSnapshot { refresh } => {
                body.extend_from_slice(&[0x18, u8::from(*refresh)]);
            }
            Self::UiSnapshot(data) => {
                if data.len() + 1 > MAX_FRAME_SIZE {
                    return Err(ProtoError::Oversized(data.len() + 1));
                }
                body.push(0x19);
                body.extend_from_slice(data);
            }
            Self::OperationError(message) => {
                let bytes = message.as_bytes();
                if bytes.len() + 1 > MAX_FRAME_SIZE {
                    return Err(ProtoError::Oversized(bytes.len() + 1));
                }
                body.push(0x1A);
                body.extend_from_slice(bytes);
            }
            Self::Shutdown => {
                body.push(0xFF);
            }
        }

        let body_len = frame.len() - 8;
        if body_len > MAX_FRAME_SIZE {
            return Err(ProtoError::Oversized(body_len));
        }
        frame[4..8].copy_from_slice(&(body_len as u32).to_be_bytes());
        Ok(frame)
    }

    /// Decode a complete length-prefixed frame.
    pub fn decode_frame(frame: &[u8]) -> Result<Self, ProtoError> {
        if frame.len() < 9 {
            return Err(ProtoError::Truncated);
        }
        if frame[0..4] != MAGIC {
            return Err(ProtoError::InvalidMagic);
        }
        let body_len = u32::from_be_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize;
        if body_len > MAX_FRAME_SIZE {
            return Err(ProtoError::Oversized(body_len));
        }
        if frame.len() < 8 + body_len || body_len == 0 {
            return Err(ProtoError::Truncated);
        }
        let body = &frame[8..8 + body_len];
        match body[0] {
            0x01 => Ok(Self::Ping(read_u64(&body[1..])?)),
            0x02 => Ok(Self::Pong(read_u64(&body[1..])?)),
            0x03 => {
                if body.len() < 2 {
                    return Err(ProtoError::Truncated);
                }
                let mode = match body[1] {
                    0 => DisplayPowerMode::Off,
                    2 => DisplayPowerMode::On,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                Ok(Self::SetDisplayPower(mode))
            }
            0x04 => {
                let text_slice = read_prefixed_slice(body, 2)?;
                let paste = body[1] != 0;
                let text = std::str::from_utf8(text_slice)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned();
                Ok(Self::SetClipboard { text, paste })
            }
            0x05 => {
                if body.len() < 18 {
                    return Err(ProtoError::Truncated);
                }
                let action = match body[1] {
                    0 => TouchAction::Down,
                    1 => TouchAction::Up,
                    2 => TouchAction::Move,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                let pointer_id = read_u64(&body[2..10])?;
                let x = i32::from_be_bytes([body[10], body[11], body[12], body[13]]);
                let y = i32::from_be_bytes([body[14], body[15], body[16], body[17]]);
                Ok(Self::InjectTouch {
                    action,
                    pointer_id,
                    x,
                    y,
                })
            }
            0x06 => Ok(Self::InjectKey {
                keycode: i32::from_be_bytes(
                    body.get(1..5)
                        .ok_or(ProtoError::Truncated)?
                        .try_into()
                        .map_err(|_| ProtoError::Truncated)?,
                ),
            }),
            0x07 => Ok(Self::GetUiTree),
            0x08 => {
                if body.len() < 18 {
                    return Err(ProtoError::Truncated);
                }
                let action = match body[1] {
                    0 => TouchAction::Down,
                    1 => TouchAction::Up,
                    2 => TouchAction::Move,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                let pointer_id = read_u64(&body[2..10])?;
                let x = i32::from_be_bytes([body[10], body[11], body[12], body[13]]);
                let y = i32::from_be_bytes([body[14], body[15], body[16], body[17]]);
                Ok(Self::InjectTouchFast {
                    action,
                    pointer_id,
                    x,
                    y,
                })
            }
            0x09 => Ok(Self::InjectKeyFast {
                keycode: i32::from_be_bytes(
                    body.get(1..5)
                        .ok_or(ProtoError::Truncated)?
                        .try_into()
                        .map_err(|_| ProtoError::Truncated)?,
                ),
            }),
            0x0A => {
                let s = std::str::from_utf8(read_prefixed_slice(body, 1)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned();
                Ok(Self::UiTreeData(s))
            }
            0x0B => {
                if body.len() < 17 {
                    return Err(ProtoError::Truncated);
                }
                Ok(Self::InjectScroll {
                    x: read_i32(&body[1..5])?,
                    y: read_i32(&body[5..9])?,
                    hscroll: read_i32(&body[9..13])?,
                    vscroll: read_i32(&body[13..17])?,
                })
            }
            0x0C => {
                if body.len() < 9 {
                    return Err(ProtoError::Truncated);
                }
                Ok(Self::InjectKeyMeta {
                    keycode: read_i32(&body[1..5])?,
                    metastate: read_i32(&body[5..9])?,
                })
            }
            0x0D => {
                let text_slice = read_prefixed_slice(body, 9)?;
                let seq = read_u64(&body[1..9])?;
                let text = std::str::from_utf8(text_slice)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned();
                Ok(Self::DeviceClipboard { seq, text })
            }
            0x0E => {
                let query = std::str::from_utf8(read_prefixed_slice(body, 1)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned();
                Ok(Self::FindUiNode { query })
            }
            0x0F => {
                if body.len() < 5 {
                    return Err(ProtoError::Truncated);
                }
                let max_size = u16::from_be_bytes([body[1], body[2]]);
                let format = match body[3] {
                    0 => FrameFormat::Jpeg,
                    1 => FrameFormat::Png,
                    2 => FrameFormat::Rgba,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                Ok(Self::GetFrame {
                    max_size,
                    format,
                    quality: body[4],
                })
            }
            0x10 => {
                let data_slice = read_prefixed_slice(body, 6)?;
                let width = u16::from_be_bytes([body[1], body[2]]);
                let height = u16::from_be_bytes([body[3], body[4]]);
                let format = match body[5] {
                    0 => FrameFormat::Jpeg,
                    1 => FrameFormat::Png,
                    2 => FrameFormat::Rgba,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                if matches!(format, FrameFormat::Rgba)
                    && data_slice.len() != usize::from(width) * usize::from(height) * 4
                {
                    return Err(ProtoError::InvalidDimensions);
                }
                Ok(Self::FrameData {
                    width,
                    height,
                    format,
                    data: data_slice.to_vec(),
                })
            }
            0x11 => {
                if body.len() < 8 {
                    return Err(ProtoError::Truncated);
                }
                let direction = match body[1] {
                    0 => AudioDirection::Downlink,
                    1 => AudioDirection::Uplink,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                let codec = match body[2] {
                    0 => AudioCodec::Pcm16,
                    1 => AudioCodec::Opus,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                Ok(Self::AudioConfig {
                    direction,
                    codec,
                    sample_rate: read_u32(&body[3..7])?,
                    channels: body[7],
                })
            }
            0x12 => {
                if body.len() < 14 {
                    return Err(ProtoError::Truncated);
                }
                let action = match body[1] {
                    0 => MouseAction::HoverMove,
                    1 => MouseAction::Down,
                    2 => MouseAction::Up,
                    3 => MouseAction::Move,
                    other => return Err(ProtoError::UnknownTag(other)),
                };
                Ok(Self::InjectMouse {
                    action,
                    buttons: read_u32(&body[2..6])?,
                    x: read_i32(&body[6..10])?,
                    y: read_i32(&body[10..14])?,
                })
            }
            0x13 => {
                let cmd = std::str::from_utf8(read_prefixed_slice(body, 1)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned();
                Ok(Self::ExecShell { cmd })
            }
            0x14 => {
                let output = std::str::from_utf8(read_prefixed_slice(body, 1)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned();
                Ok(Self::ShellOutput { output })
            }
            0x15 => Ok(Self::GetUiTreeBin),
            0x16 => Ok(Self::UiTreeBin(read_prefixed_slice(body, 1)?.to_vec())),
            0x17 => Ok(Self::GetClipboard),
            0x18 => Ok(Self::GetUiSnapshot {
                refresh: *body.get(1).ok_or(ProtoError::Truncated)? != 0,
            }),
            0x19 => Ok(Self::UiSnapshot(body[1..].to_vec())),
            0x1A => Ok(Self::OperationError(
                std::str::from_utf8(&body[1..])
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned(),
            )),
            0xFF => Ok(Self::Shutdown),
            other => Err(ProtoError::UnknownTag(other)),
        }
    }
}

fn read_i32(slice: &[u8]) -> Result<i32, ProtoError> {
    let arr: [u8; 4] = slice
        .get(0..4)
        .ok_or(ProtoError::Truncated)?
        .try_into()
        .map_err(|_| ProtoError::Truncated)?;
    Ok(i32::from_be_bytes(arr))
}

fn read_u32(slice: &[u8]) -> Result<u32, ProtoError> {
    let arr: [u8; 4] = slice
        .get(0..4)
        .ok_or(ProtoError::Truncated)?
        .try_into()
        .map_err(|_| ProtoError::Truncated)?;
    Ok(u32::from_be_bytes(arr))
}

fn read_u64(slice: &[u8]) -> Result<u64, ProtoError> {
    let arr: [u8; 8] = slice
        .get(0..8)
        .ok_or(ProtoError::Truncated)?
        .try_into()
        .map_err(|_| ProtoError::Truncated)?;
    Ok(u64::from_be_bytes(arr))
}

fn read_prefixed_slice(body: &[u8], len_offset: usize) -> Result<&[u8], ProtoError> {
    let len_end = len_offset.checked_add(4).ok_or(ProtoError::Truncated)?;
    let len_bytes = body.get(len_offset..len_end).ok_or(ProtoError::Truncated)?;
    let len = read_u32(len_bytes)? as usize;
    if len > MAX_FRAME_SIZE {
        return Err(ProtoError::Oversized(len));
    }
    let payload_end = len_end.checked_add(len).ok_or(ProtoError::Oversized(len))?;
    body.get(len_end..payload_end).ok_or(ProtoError::Truncated)
}

/// Scale static image `(w, h)` so `max(w, h) <= max_size` (`0` = unlimited) and both edges >= 1 px.
pub fn scale_image_for_max_size(w: u16, h: u16, max_size: u16) -> Result<(u16, u16), ProtoError> {
    if w == 0 || h == 0 {
        return Err(ProtoError::InvalidDimensions);
    }
    if max_size == 0 || (w <= max_size && h <= max_size) {
        return Ok((w, h));
    }
    let (sw, sh) = if w >= h {
        let nw = max_size;
        let nh = ((u32::from(h) * u32::from(max_size)) / u32::from(w)) as u16;
        (nw.max(1), nh.max(1))
    } else {
        let nh = max_size;
        let nw = ((u32::from(w) * u32::from(max_size)) / u32::from(h)) as u16;
        (nw.max(1), nh.max(1))
    };
    Ok((sw, sh))
}

/// Scale video `(w, h)` with codec alignment (>= 16 px); rejects impossible `max_size` (`1..16`).
pub fn scale_video_for_max_size(w: u16, h: u16, max_size: u16) -> Result<(u16, u16), ProtoError> {
    if w < 16 || h < 16 || (max_size > 0 && max_size < 16) {
        return Err(ProtoError::InvalidDimensions);
    }
    if max_size == 0 || (w <= max_size && h <= max_size) {
        return Ok((w & !1, h & !1));
    }
    let (sw, sh) = if w >= h {
        let nw = max_size;
        let nh = ((u32::from(h) * u32::from(max_size)) / u32::from(w)) as u16;
        (nw, nh)
    } else {
        let nh = max_size;
        let nw = ((u32::from(w) * u32::from(max_size)) / u32::from(h)) as u16;
        (nw, nh)
    };
    let aw = sw & !7;
    let ah = sh & !7;
    if aw < 16 || ah < 16 {
        return Err(ProtoError::InvalidDimensions);
    }
    Ok((aw, ah))
}

/// Scale `(w, h)` so `max(w, h) <= max_size` while keeping aspect ratio and alignment.
pub fn scale_for_max_size(w: u16, h: u16, max_size: u16) -> (u16, u16) {
    scale_video_for_max_size(w, h, max_size).unwrap_or((16, 16))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiNodeBin {
    pub id: String,
    pub text: String,
    pub desc: String,
    pub clickable: bool,
    pub bounds: [i32; 4],
}

#[derive(Debug, PartialEq, Eq)]
pub struct UiSnapshot {
    pub active_package: Option<String>,
    pub nodes: Vec<UiNodeBin>,
}

/// Decode a two-byte package length, UTF-8 package name and the regular P5UI tree.
pub fn decode_ui_snapshot(buf: &[u8]) -> Result<UiSnapshot, ProtoError> {
    let (len, rest) = buf.split_first_chunk::<2>().ok_or(ProtoError::Truncated)?;
    let (package, nodes) = rest
        .split_at_checked(usize::from(u16::from_be_bytes(*len)))
        .ok_or(ProtoError::Truncated)?;
    let package = std::str::from_utf8(package).map_err(|_| ProtoError::InvalidUtf8)?;
    Ok(UiSnapshot {
        active_package: (!package.is_empty()).then(|| package.to_owned()),
        nodes: decode_ui_bin(nodes)?,
    })
}

/// Decode compact binary `P5UI` node list emitted by `Server.getUiTreeBin()`.
pub fn decode_ui_bin(mut buf: &[u8]) -> Result<Vec<UiNodeBin>, ProtoError> {
    fn take<const N: usize>(buf: &mut &[u8]) -> Result<[u8; N], ProtoError> {
        let (bytes, tail) = buf.split_first_chunk::<N>().ok_or(ProtoError::Truncated)?;
        *buf = tail;
        Ok(*bytes)
    }

    fn read_str(buf: &mut &[u8]) -> Result<String, ProtoError> {
        let len = u16::from_be_bytes(take::<2>(buf)?) as usize;
        let (bytes, tail) = buf.split_at_checked(len).ok_or(ProtoError::Truncated)?;
        *buf = tail;
        Ok(std::str::from_utf8(bytes)
            .map_err(|_| ProtoError::InvalidUtf8)?
            .to_owned())
    }

    let count = u16::from_be_bytes(take::<2>(&mut buf)?) as usize;
    // Each node has 17 fixed bytes and three 2-byte string lengths.
    let mut out = Vec::with_capacity(count.min(buf.len() / 23));
    for _ in 0..count {
        let fixed = take::<17>(&mut buf)?;
        let bounds = [
            i32::from_be_bytes(fixed[1..5].try_into().unwrap()),
            i32::from_be_bytes(fixed[5..9].try_into().unwrap()),
            i32::from_be_bytes(fixed[9..13].try_into().unwrap()),
            i32::from_be_bytes(fixed[13..17].try_into().unwrap()),
        ];
        let id = read_str(&mut buf)?;
        let text = read_str(&mut buf)?;
        let desc = read_str(&mut buf)?;
        out.push(UiNodeBin {
            id,
            text,
            desc,
            clickable: fixed[0] != 0,
            bounds,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioPacket {
    pub sample_rate: u32,
    pub channels: u8,
    pub pts_us: u64,
    pub payload: Vec<u8>,
}

impl AudioPacket {
    /// Encode as `AUDIO_MAGIC (4) | sample_rate (4) | channels (1) | pts_us (8) | len (4) | payload`.
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        if self.payload.len() > MAX_FRAME_SIZE {
            return Err(ProtoError::Oversized(self.payload.len()));
        }
        let len = u32::try_from(self.payload.len())
            .map_err(|_| ProtoError::Oversized(self.payload.len()))?;
        let mut out = Vec::with_capacity(21 + self.payload.len());
        out.extend_from_slice(&AUDIO_MAGIC);
        out.extend_from_slice(&self.sample_rate.to_be_bytes());
        out.push(self.channels);
        out.extend_from_slice(&self.pts_us.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    pub fn decode_header(hdr: &[u8; 21]) -> Result<(u32, u8, u64, usize), ProtoError> {
        if hdr[0..4] != AUDIO_MAGIC {
            return Err(ProtoError::InvalidMagic);
        }
        let sample_rate = read_u32(&hdr[4..8])?;
        let channels = hdr[8];
        let pts_us = read_u64(&hdr[9..17])?;
        let len = read_u32(&hdr[17..21])? as usize;
        if len > MAX_FRAME_SIZE {
            return Err(ProtoError::Oversized(len));
        }
        Ok((sample_rate, channels, pts_us, len))
    }

    pub fn decode(frame: &[u8]) -> Result<Self, ProtoError> {
        let hdr: &[u8; 21] = frame.get(0..21).and_then(|s| s.try_into().ok()).ok_or(ProtoError::Truncated)?;
        let (sample_rate, channels, pts_us, len) = Self::decode_header(hdr)?;
        if frame.len() < 21 + len {
            return Err(ProtoError::Truncated);
        }
        Ok(Self {
            sample_rate,
            channels,
            pts_us,
            payload: frame[21..21 + len].to_vec(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacket {
    pub width: u16,
    pub height: u16,
    pub pts_us: u64,
    pub is_config: bool,
    pub is_keyframe: bool,
    pub payload: Vec<u8>,
}

impl VideoPacket {
    /// Encode as `VIDEO_MAGIC (4) | width (2) | height (2) | pts_us (8) | flags (1) | len (4) | payload`.
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        if self.payload.len() > MAX_FRAME_SIZE {
            return Err(ProtoError::Oversized(self.payload.len()));
        }
        let flags = u8::from(self.is_config) | (u8::from(self.is_keyframe) << 1);
        let len = u32::try_from(self.payload.len())
            .map_err(|_| ProtoError::Oversized(self.payload.len()))?;
        let mut out = Vec::with_capacity(21 + self.payload.len());
        out.extend_from_slice(&VIDEO_MAGIC);
        out.extend_from_slice(&self.width.to_be_bytes());
        out.extend_from_slice(&self.height.to_be_bytes());
        out.extend_from_slice(&self.pts_us.to_be_bytes());
        out.push(flags);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    pub fn decode_header(hdr: &[u8; 21]) -> Result<(u16, u16, u64, bool, bool, usize), ProtoError> {
        if hdr[0..4] != VIDEO_MAGIC {
            return Err(ProtoError::InvalidMagic);
        }
        let width = u16::from_be_bytes([hdr[4], hdr[5]]);
        let height = u16::from_be_bytes([hdr[6], hdr[7]]);
        let pts_us = read_u64(&hdr[8..16])?;
        let flags = hdr[16];
        let is_config = (flags & 0x01) != 0;
        let is_keyframe = (flags & 0x02) != 0;
        let len = read_u32(&hdr[17..21])? as usize;
        if len > MAX_FRAME_SIZE {
            return Err(ProtoError::Oversized(len));
        }
        Ok((width, height, pts_us, is_config, is_keyframe, len))
    }

    pub fn decode(frame: &[u8]) -> Result<Self, ProtoError> {
        let hdr: &[u8; 21] = frame.get(0..21).and_then(|s| s.try_into().ok()).ok_or(ProtoError::Truncated)?;
        let (width, height, pts_us, is_config, is_keyframe, len) = Self::decode_header(hdr)?;
        if frame.len() < 21 + len {
            return Err(ProtoError::Truncated);
        }
        Ok(Self {
            width,
            height,
            pts_us,
            is_config,
            is_keyframe,
            payload: frame[21..21 + len].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn t14_09_snapshot_preserves_package_and_refresh() {
        let req = ControlMsg::GetUiSnapshot { refresh: true };
        assert_eq!(ControlMsg::decode_frame(&req.encode_frame().unwrap()).unwrap(), req);
        let mut bytes = vec![0, 3, b'a', b'.', b'b', 0, 0];
        let snapshot = decode_ui_snapshot(&bytes).unwrap();
        assert_eq!(snapshot.active_package.as_deref(), Some("a.b"));
        assert!(snapshot.nodes.is_empty());
        bytes[2] = 0xff;
        assert_eq!(decode_ui_snapshot(&bytes), Err(ProtoError::InvalidUtf8));
        assert_eq!(decode_ui_snapshot(&[0, 3, b'a']), Err(ProtoError::Truncated));
    }

    use super::*;

    #[test]
    fn t0_04_and_t2_01_roundtrip_control_messages() {
        let cases = vec![
            ControlMsg::Ping(42),
            ControlMsg::Pong(42),
            ControlMsg::SetDisplayPower(DisplayPowerMode::Off),
            ControlMsg::SetDisplayPower(DisplayPowerMode::On),
            ControlMsg::SetClipboard {
                text: "Mới bắt đầu dùng Creator Studio Bizbox!".to_owned(),
                paste: true,
            },
            ControlMsg::InjectTouch {
                action: TouchAction::Down,
                pointer_id: 1,
                x: 540,
                y: 1200,
            },
            ControlMsg::InjectKey { keycode: 4 },
            ControlMsg::GetUiTree,
            ControlMsg::Shutdown,
        ];

        for msg in cases {
            let encoded = msg.encode_frame().expect("encode must succeed");
            let decoded = ControlMsg::decode_frame(&encoded).expect("decode must succeed");
            assert_eq!(msg, decoded);
        }
    }

    #[test]
    fn t2_02_rejects_malformed_and_oversized_frames() {
        assert_eq!(ControlMsg::decode_frame(b"BAD!12345"), Err(ProtoError::InvalidMagic));
        assert_eq!(ControlMsg::decode_frame(b"P5RM"), Err(ProtoError::Truncated));

        let mut oversized = Vec::from(MAGIC);
        oversized.extend_from_slice(&((MAX_FRAME_SIZE as u32) + 1).to_be_bytes());
        oversized.push(0x01);
        assert_eq!(
            ControlMsg::decode_frame(&oversized),
            Err(ProtoError::Oversized(MAX_FRAME_SIZE + 1))
        );
    }

    #[test]
    fn t4_01_video_packet_roundtrip() {
        let cfg = VideoPacket {
            width: 1080,
            height: 2340,
            pts_us: 0,
            is_config: true,
            is_keyframe: false,
            payload: vec![0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x28],
        };
        let encoded = cfg.encode().unwrap();
        let decoded = VideoPacket::decode(&encoded).unwrap();
        assert_eq!(cfg, decoded);

        let idr = VideoPacket {
            width: 1080,
            height: 2340,
            pts_us: 33_333,
            is_config: false,
            is_keyframe: true,
            payload: vec![0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84],
        };
        assert_eq!(VideoPacket::decode(&idr.encode().unwrap()).unwrap(), idr);
    }

    #[test]
    fn t5_01_scale_for_max_size_preserves_aspect_and_alignment() {
        let (pw, ph) = scale_for_max_size(1080, 2340, 1024);
        assert!(pw <= 1024 && ph <= 1024);
        assert_eq!(pw % 8, 0);
        assert_eq!(ph % 8, 0);

        let (fw, fh) = scale_for_max_size(1768, 2208, 1280);
        assert!(fw <= 1280 && fh <= 1280);
        assert_eq!(fw % 8, 0);
        assert_eq!(fh % 8, 0);
    }

    #[test]
    fn t6_01_and_t7_01_scroll_keymeta_and_audio_roundtrip() {
        let scroll = ControlMsg::InjectScroll {
            x: 540,
            y: 1200,
            hscroll: 0,
            vscroll: -2,
        };
        assert_eq!(
            ControlMsg::decode_frame(&scroll.encode_frame().unwrap()).unwrap(),
            scroll
        );

        let key_meta = ControlMsg::InjectKeyMeta {
            keycode: 29,
            metastate: 0x1000,
        };
        assert_eq!(
            ControlMsg::decode_frame(&key_meta.encode_frame().unwrap()).unwrap(),
            key_meta
        );

        let clip = ControlMsg::DeviceClipboard {
            seq: 5,
            text: "Xin chào Fold 3".to_owned(),
        };
        assert_eq!(
            ControlMsg::decode_frame(&clip.encode_frame().unwrap()).unwrap(),
            clip
        );

        let audio = AudioPacket {
            sample_rate: 48_000,
            channels: 2,
            pts_us: 12_345,
            payload: vec![0xAA, 0xBB, 0xCC, 0xDD],
        };
        assert_eq!(AudioPacket::decode(&audio.encode().unwrap()).unwrap(), audio);
    }

    #[test]
    fn t10_02_get_frame_audio_config_and_inject_mouse_roundtrip() {
        let cases = vec![
            ControlMsg::GetFrame {
                max_size: 1080,
                format: FrameFormat::Jpeg,
                quality: 85,
            },
            ControlMsg::FrameData {
                width: 720,
                height: 1560,
                format: FrameFormat::Jpeg,
                data: vec![0xFF, 0xD8, 0xFF, 0xE0],
            },
            ControlMsg::AudioConfig {
                direction: AudioDirection::Uplink,
                codec: AudioCodec::Opus,
                sample_rate: 48_000,
                channels: 2,
            },
            ControlMsg::InjectMouse {
                action: MouseAction::HoverMove,
                buttons: 0,
                x: 540,
                y: 1200,
            },
            ControlMsg::ExecShell {
                cmd: "getprop ro.product.model".to_owned(),
            },
            ControlMsg::ShellOutput {
                output: "Pixel 5".to_owned(),
            },
            ControlMsg::GetUiTreeBin,
            ControlMsg::GetClipboard,
            ControlMsg::UiTreeBin(vec![0, 1, 1, 0, 0, 0, 10, 0, 0, 0, 20, 0, 0, 0, 30, 0, 0, 0, 40, 0, 2, b'i', b'd', 0, 2, b'h', b'i', 0, 0]),
        ];
        for msg in cases {
            let enc = msg.encode_frame().unwrap();
            assert_eq!(ControlMsg::decode_frame(&enc).unwrap(), msg);
        }
        let nodes = decode_ui_bin(&[0, 1, 1, 0, 0, 0, 10, 0, 0, 0, 20, 0, 0, 0, 30, 0, 0, 0, 40, 0, 2, b'i', b'd', 0, 2, b'h', b'i', 0, 0]).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].text, "hi");
        assert_eq!(nodes[0].bounds, [10, 20, 30, 40]);
    }

    #[test]
    fn t13_11_scale_image_for_max_size_contract() {
        // Invalid source dimensions
        assert_eq!(scale_image_for_max_size(0, 1080, 720), Err(ProtoError::InvalidDimensions));
        assert_eq!(scale_image_for_max_size(1080, 0, 720), Err(ProtoError::InvalidDimensions));

        // Zero max_size preserves original dimensions (including odd)
        assert_eq!(scale_image_for_max_size(101, 103, 0), Ok((101, 103)));

        // Portrait, landscape, square, odd across limits 1, 15, 16, 720, and source-equal
        for (w, h) in [(1080u16, 2340u16), (2340, 1080), (1000, 1000), (101, 203)] {
            assert_eq!(scale_image_for_max_size(w, h, w.max(h)), Ok((w, h)));
            for lim in [1u16, 15, 16, 720] {
                let (ow, oh) = scale_image_for_max_size(w, h, lim).unwrap();
                assert!(ow >= 1 && oh >= 1);
                assert!(ow <= lim && oh <= lim, "({ow},{oh}) exceeded {lim}");
            }
        }
        assert_eq!(scale_image_for_max_size(1080, 2340, 720), Ok((332, 720)));
    }

    #[test]
    fn t13_12_scale_video_for_max_size_alignment_and_rejects_impossible() {
        assert_eq!(scale_video_for_max_size(1080, 2340, 1), Err(ProtoError::InvalidDimensions));
        assert_eq!(scale_video_for_max_size(1080, 2340, 15), Err(ProtoError::InvalidDimensions));
        // Extreme aspect ratio where short edge < 16 after scaling
        assert_eq!(scale_video_for_max_size(1080, 2340, 20), Err(ProtoError::InvalidDimensions));

        // Portrait & landscape near alignment boundary
        let (pw, ph) = scale_video_for_max_size(1080, 2340, 720).unwrap();
        assert_eq!((pw % 8, ph % 8), (0, 0));
        assert!(pw >= 16 && ph >= 16 && pw <= 720 && ph <= 720);

        let (lw, lh) = scale_video_for_max_size(2340, 1080, 720).unwrap();
        assert_eq!((lw % 8, lh % 8), (0, 0));
        assert!(lw >= 16 && lh >= 16 && lw <= 720 && lh <= 720);
    }

    #[test]
    fn high_fix_rejects_short_body_and_length_overflow_without_panic() {
        for tag in [0x0Au8, 0x0E, 0x13, 0x14, 0x16] {
            assert_eq!(
                ControlMsg::decode_frame(&[b'P', b'5', b'R', b'M', 0, 0, 0, 1, tag]),
                Err(ProtoError::Truncated)
            );
        }
        // SetClipboard with inner len = 0xFFFF_FFFC (must not overflow on 32-bit or panic)
        let frame = [b'P', b'5', b'R', b'M', 0, 0, 0, 6, 0x04, 0x00, 0xFF, 0xFF, 0xFF, 0xFC];
        assert_eq!(ControlMsg::decode_frame(&frame), Err(ProtoError::Oversized(0xFFFF_FFFC)));
    }
}
