//! Host-side client for communicating with `device-server` over forwarded TCP.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use box_device_proto::{
    ControlMsg, DisplayPowerMode, FrameFormat, MAX_FRAME_SIZE, ProtoError, TouchAction, UiNodeBin,
    UiSnapshot, decode_ui_bin, decode_ui_snapshot,
};

#[derive(Debug)]
pub enum RemoteError {
    Io(io::Error),
    Proto(ProtoError),
    Operation(String),
}

impl From<io::Error> for RemoteError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<ProtoError> for RemoteError {
    fn from(e: ProtoError) -> Self {
        Self::Proto(e)
    }
}

pub struct RemoteClient {
    stream: TcpStream,
}

impl RemoteClient {
    pub fn connect(addr: impl ToSocketAddrs) -> Result<Self, RemoteError> {
        let resolved: SocketAddr = addr
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "no address"))?;
        let stream = TcpStream::connect_timeout(&resolved, Duration::from_secs(5))?;
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(Self { stream })
    }

    pub fn send(&mut self, msg: &ControlMsg) -> Result<ControlMsg, RemoteError> {
        let frame = msg.encode_frame()?;
        self.stream.write_all(&frame)?;
        self.stream.flush()?;

        let mut hdr = [0u8; 8];
        self.stream.read_exact(&mut hdr)?;
        if hdr[0..4] != box_device_proto::MAGIC {
            return Err(RemoteError::Proto(ProtoError::InvalidMagic));
        }
        let body_len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        if body_len == 0 {
            return Err(RemoteError::Proto(ProtoError::Truncated));
        }
        if body_len > MAX_FRAME_SIZE {
            return Err(RemoteError::Proto(ProtoError::Oversized(body_len)));
        }
        let mut full = Vec::with_capacity(8 + body_len);
        full.extend_from_slice(&hdr);
        let mut body = vec![0u8; body_len];
        self.stream.read_exact(&mut body)?;
        full.extend_from_slice(&body);
        match ControlMsg::decode_frame(&full)? {
            ControlMsg::OperationError(error) => Err(RemoteError::Operation(error)),
            reply => Ok(reply),
        }
    }

    pub fn ping(&mut self, seq: u64) -> Result<u64, RemoteError> {
        match self.send(&ControlMsg::Ping(seq))? {
            ControlMsg::Pong(n) => Ok(n),
            _ => Err(RemoteError::Proto(ProtoError::UnknownTag(0))),
        }
    }

    pub fn set_display_power(&mut self, mode: DisplayPowerMode) -> Result<(), RemoteError> {
        self.send(&ControlMsg::SetDisplayPower(mode))?;
        Ok(())
    }

    pub fn set_clipboard(&mut self, text: &str, paste: bool) -> Result<(), RemoteError> {
        self.send(&ControlMsg::SetClipboard {
            text: text.to_owned(),
            paste,
        })?;
        Ok(())
    }

    pub fn tap(&mut self, x: i32, y: i32) -> Result<(), RemoteError> {
        self.send(&ControlMsg::InjectTouch {
            action: TouchAction::Down,
            pointer_id: 1,
            x,
            y,
        })?;
        self.send(&ControlMsg::InjectTouch {
            action: TouchAction::Up,
            pointer_id: 1,
            x,
            y,
        })?;
        Ok(())
    }

    pub fn inject_key(&mut self, keycode: i32) -> Result<(), RemoteError> {
        self.send(&ControlMsg::InjectKey { keycode })?;
        Ok(())
    }

    /// Fire-and-forget pipelined write (no Pong wait); pair with `ping()` as a sync barrier.
    pub fn send_pipelined(&mut self, msg: &ControlMsg) -> Result<(), RemoteError> {
        let frame = msg.encode_frame()?;
        self.stream.write_all(&frame)?;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), RemoteError> {
        self.stream.flush()?;
        Ok(())
    }

    pub fn get_ui_tree(&mut self) -> Result<String, RemoteError> {
        match self.send(&ControlMsg::GetUiTree)? {
            ControlMsg::UiTreeData(json) => Ok(json),
            _ => Err(RemoteError::Proto(ProtoError::UnknownTag(0))),
        }
    }

    pub fn find_ui_node(&mut self, query: &str) -> Result<String, RemoteError> {
        match self.send(&ControlMsg::FindUiNode {
            query: query.to_owned(),
        })? {
            ControlMsg::UiTreeData(json) => Ok(json),
            _ => Err(RemoteError::Proto(ProtoError::UnknownTag(0))),
        }
    }

    pub fn tap_fast(&mut self, x: i32, y: i32) -> Result<(), RemoteError> {
        self.send_pipelined(&ControlMsg::InjectTouchFast {
            action: TouchAction::Down,
            pointer_id: 1,
            x,
            y,
        })?;
        self.send_pipelined(&ControlMsg::InjectTouchFast {
            action: TouchAction::Up,
            pointer_id: 1,
            x,
            y,
        })?;
        self.flush()?;
        let _ = self.ping(0)?;
        Ok(())
    }

    pub fn swipe_fast(
        &mut self,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        steps: usize,
    ) -> Result<(), RemoteError> {
        let steps = steps.max(2);
        self.send_pipelined(&ControlMsg::InjectTouchFast {
            action: TouchAction::Down,
            pointer_id: 1,
            x: x1,
            y: y1,
        })?;
        for i in 1..steps {
            let t = i as f32 / steps as f32;
            let x = x1 + ((x2 - x1) as f32 * t) as i32;
            let y = y1 + ((y2 - y1) as f32 * t) as i32;
            self.send_pipelined(&ControlMsg::InjectTouchFast {
                action: TouchAction::Move,
                pointer_id: 1,
                x,
                y,
            })?;
        }
        self.send_pipelined(&ControlMsg::InjectTouchFast {
            action: TouchAction::Up,
            pointer_id: 1,
            x: x2,
            y: y2,
        })?;
        self.flush()?;
        let _ = self.ping(0)?;
        Ok(())
    }

    pub fn get_frame(
        &mut self,
        max_size: u16,
        format: FrameFormat,
        quality: u8,
    ) -> Result<(u16, u16, Vec<u8>), RemoteError> {
        match self.send(&ControlMsg::GetFrame {
            max_size,
            format,
            quality,
        })? {
            ControlMsg::FrameData {
                width,
                height,
                data,
                ..
            } => Ok((width, height, data)),
            _ => Err(RemoteError::Proto(ProtoError::UnknownTag(0))),
        }
    }

    /// Send touch events on one timeline, including the hold time for a long press.
    pub fn timed_swipe(
        &mut self,
        from: (i32, i32),
        to: (i32, i32),
        duration: Duration,
    ) -> Result<(), RemoteError> {
        let steps = if from == to {
            1
        } else {
            (duration.as_millis() / 16).clamp(1, 120) as u32
        };
        let started = Instant::now();
        self.send(&ControlMsg::InjectTouch {
            action: TouchAction::Down,
            pointer_id: 1,
            x: from.0,
            y: from.1,
        })?;
        for step in 1..=steps {
            std::thread::sleep((duration * step / steps).saturating_sub(started.elapsed()));
            let interpolate = |start: i32, end: i32| {
                let delta = i64::from(end) - i64::from(start);
                (i64::from(start) + delta * i64::from(step) / i64::from(steps)) as i32
            };
            if step == steps {
                self.send(&ControlMsg::InjectTouch {
                    action: TouchAction::Up, pointer_id: 1, x: to.0, y: to.1,
                })?;
            } else {
                self.send_pipelined(&ControlMsg::InjectTouchFast {
                    action: TouchAction::Move, pointer_id: 1,
                    x: interpolate(from.0, to.0), y: interpolate(from.1, to.1),
                })?;
            }
        }
        Ok(())
    }

    pub fn exec_shell(&mut self, cmd: &str) -> Result<String, RemoteError> {
        match self.send(&ControlMsg::ExecShell {
            cmd: cmd.to_owned(),
        })? {
            ControlMsg::ShellOutput { output } => Ok(output),
            _ => Err(RemoteError::Proto(ProtoError::UnknownTag(0))),
        }
    }

    pub fn get_ui_tree_bin(&mut self) -> Result<Vec<UiNodeBin>, RemoteError> {
        match self.send(&ControlMsg::GetUiTreeBin)? {
            ControlMsg::UiTreeBin(bytes) => Ok(decode_ui_bin(&bytes)?),
            _ => Err(RemoteError::Proto(ProtoError::UnknownTag(0))),
        }
    }

    pub fn get_ui_snapshot(&mut self, refresh: bool) -> Result<UiSnapshot, RemoteError> {
        match self.send(&ControlMsg::GetUiSnapshot { refresh })? {
            ControlMsg::UiSnapshot(data) => Ok(decode_ui_snapshot(&data)?),
            _ => Err(RemoteError::Operation("Android agent does not support snapshots".into())),
        }
    }

    pub fn get_clipboard(&mut self) -> Result<String, RemoteError> {
        match self.send(&ControlMsg::GetClipboard)? {
            ControlMsg::DeviceClipboard { text, .. } => Ok(text),
            _ => Err(RemoteError::Proto(ProtoError::UnknownTag(0))),
        }
    }

    pub fn shutdown(&mut self) -> Result<(), RemoteError> {
        self.send(&ControlMsg::Shutdown)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn t2_01_host_client_ping_and_tap_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            for expected_seq in [10u64, 0, 0, 0, u64::MAX] {
                let mut hdr = [0u8; 8];
                sock.read_exact(&mut hdr).unwrap();
                let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                let mut body = vec![0u8; len];
                sock.read_exact(&mut body).unwrap();
                let resp = ControlMsg::Pong(expected_seq).encode_frame().unwrap();
                sock.write_all(&resp).unwrap();
            }
        });

        let mut client = RemoteClient::connect(addr).unwrap();
        assert_eq!(client.ping(10).unwrap(), 10);
        client.set_display_power(DisplayPowerMode::Off).unwrap();
        client.tap(540, 1200).unwrap();
        client.shutdown().unwrap();
        srv.join().unwrap();
    }
}
