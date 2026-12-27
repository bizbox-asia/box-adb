//! Frame decoding for control messages.

use crate::codec::{read_i32, read_prefixed_slice, read_u32, read_u64};
use crate::consts::{MAGIC, MAX_FRAME_SIZE};
use crate::msg::{
    AudioCodec, AudioDirection, ControlMsg, DisplayPowerMode, FrameFormat, MouseAction, TouchAction,
};
use crate::ProtoError;

fn read_display_string(rest: &mut &[u8]) -> Result<String, ProtoError> {
    let len = read_u32(rest)? as usize;
    if len > MAX_FRAME_SIZE {
        return Err(ProtoError::Oversized(len));
    }
    let end = 4usize.checked_add(len).ok_or(ProtoError::Oversized(len))?;
    let slice = rest.get(..end).ok_or(ProtoError::Truncated)?;
    *rest = &rest[end..];
    std::str::from_utf8(&slice[4..])
        .map_err(|_| ProtoError::InvalidUtf8)
        .map(str::to_owned)
}

impl ControlMsg {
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
            0x1B => Ok(Self::GetUiDelta {
                base_seq: u64::from_be_bytes(
                    body.get(1..9)
                        .ok_or(ProtoError::Truncated)?
                        .try_into()
                        .unwrap(),
                ),
            }),
            0x1C => Ok(Self::UiDelta(read_prefixed_slice(body, 1)?.to_vec())),
            0x1D => Ok(Self::GetUiEvents {
                since: u64::from_be_bytes(
                    body.get(1..9)
                        .ok_or(ProtoError::Truncated)?
                        .try_into()
                        .unwrap(),
                ),
            }),
            0x1E => Ok(Self::UiEvents(read_prefixed_slice(body, 1)?.to_vec())),
            0x1F => {
                if body.len() < 5 {
                    return Err(ProtoError::Truncated);
                }
                let action = u32::from_be_bytes([body[1], body[2], body[3], body[4]]);
                let query = read_prefixed_slice(body, 5)?;
                let text_offset = 5 + 4 + query.len();
                let text = read_prefixed_slice(body, text_offset)?;
                Ok(Self::UiPerform {
                    query: std::str::from_utf8(query)
                        .map_err(|_| ProtoError::InvalidUtf8)?
                        .to_owned(),
                    action,
                    text: std::str::from_utf8(text)
                        .map_err(|_| ProtoError::InvalidUtf8)?
                        .to_owned(),
                })
            }
            0x20 => {
                if body.len() < 2 {
                    return Err(ProtoError::Truncated);
                }
                let ok = body[1] != 0;
                let node = std::str::from_utf8(read_prefixed_slice(body, 2)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned();
                Ok(Self::UiPerformed { ok, node })
            }
            0x1A => Ok(Self::OperationError(
                std::str::from_utf8(&body[1..])
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned(),
            )),
            0x21 => Ok(Self::ListDisplays),
            0x22 => {
                let mut rest = body.get(1..).ok_or(ProtoError::Truncated)?;
                let count = read_u32(rest)? as usize;
                rest = &rest[4..];
                let mut displays = Vec::with_capacity(count.min(rest.len() / 20));
                for _ in 0..count {
                    if rest.len() < 20 {
                        return Err(ProtoError::Truncated);
                    }
                    let id = read_i32(&rest[0..4])?;
                    let width = read_i32(&rest[4..8])?;
                    let height = read_i32(&rest[8..12])?;
                    let dpi = read_i32(&rest[12..16])?;
                    let rotation = read_i32(&rest[16..20])?;
                    rest = &rest[20..];
                    let kind = read_display_string(&mut rest)?;
                    let name = read_display_string(&mut rest)?;
                    displays.push(crate::msg::DisplayDescriptor {
                        id,
                        width,
                        height,
                        dpi,
                        rotation,
                        kind,
                        name,
                    });
                }
                Ok(Self::DisplayList(displays))
            }
            0x23 => Ok(Self::UhidCreate {
                kind: crate::hid::HidDeviceKind::from_code(
                    *body.get(1).ok_or(ProtoError::Truncated)?,
                )?,
            }),
            0x24 => Ok(Self::UhidDestroy {
                kind: crate::hid::HidDeviceKind::from_code(
                    *body.get(1).ok_or(ProtoError::Truncated)?,
                )?,
            }),
            0x25 => {
                let kind = crate::hid::HidDeviceKind::from_code(
                    *body.get(1).ok_or(ProtoError::Truncated)?,
                )?;
                let report = read_prefixed_slice(body, 2)?.to_vec();
                Ok(Self::UhidInput { kind, report })
            }
            0x26 => Ok(Self::ResolveApp {
                name: std::str::from_utf8(read_prefixed_slice(body, 1)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned(),
            }),
            0x27 => Ok(Self::AppResolved {
                package: std::str::from_utf8(read_prefixed_slice(body, 1)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned(),
            }),
            0x28 => Ok(Self::KeepActive),
            0x29 => Ok(Self::InjectText {
                text: std::str::from_utf8(read_prefixed_slice(body, 1)?)
                    .map_err(|_| ProtoError::InvalidUtf8)?
                    .to_owned(),
            }),
            0xFF => Ok(Self::Shutdown),
            other => Err(ProtoError::UnknownTag(other)),
        }
    }
}
