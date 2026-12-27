//! Unit tests for the remote control client.

use std::io::{Read, Write};

use box_proto::{ControlMsg, DisplayPowerMode};

use super::*;
use std::net::TcpListener;
use std::thread;

#[test]
fn list_displays_roundtrips_descriptors() {
    use box_proto::DisplayDescriptor;

    let displays = vec![
        DisplayDescriptor {
            id: 0,
            width: 1080,
            height: 2340,
            dpi: 440,
            rotation: 0,
            kind: "internal".to_owned(),
            name: "Built-in Screen".to_owned(),
        },
        DisplayDescriptor {
            id: 2,
            width: 1280,
            height: 720,
            dpi: 160,
            rotation: 1,
            kind: "virtual".to_owned(),
            name: "box-adb".to_owned(),
        },
    ];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let expected = displays.clone();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr).unwrap();
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut body = vec![0u8; len];
        sock.read_exact(&mut body).unwrap();
        let mut request = hdr.to_vec();
        request.extend_from_slice(&body);
        assert_eq!(
            ControlMsg::decode_frame(&request).unwrap(),
            ControlMsg::ListDisplays
        );
        let reply = ControlMsg::DisplayList(displays).encode_frame().unwrap();
        sock.write_all(&reply).unwrap();
    });

    let mut client = RemoteClient::connect(addr).unwrap();
    assert_eq!(client.list_displays().unwrap(), expected);
    srv.join().unwrap();
}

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

#[test]
fn issue_9_uhid_create_input_destroy_roundtrip() {
    use box_proto::HidDeviceKind;

    fn read_msg(sock: &mut std::net::TcpStream) -> ControlMsg {
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr).unwrap();
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut frame = hdr.to_vec();
        frame.resize(8 + len, 0);
        sock.read_exact(&mut frame[8..]).unwrap();
        ControlMsg::decode_frame(&frame).unwrap()
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut received = Vec::new();
        for _ in 0..2 {
            received.push(read_msg(&mut sock));
            let reply = ControlMsg::Pong(0).encode_frame().unwrap();
            sock.write_all(&reply).unwrap();
        }
        // UhidInput is fire-and-forget: no reply is written.
        received.push(read_msg(&mut sock));
        received
    });

    let mut client = RemoteClient::connect(addr).unwrap();
    client.create_uhid(HidDeviceKind::Keyboard).unwrap();
    client.destroy_uhid(HidDeviceKind::Keyboard).unwrap();
    client
        .send_uhid_input(
            HidDeviceKind::Keyboard,
            &[0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
        )
        .unwrap();
    client.flush().unwrap();
    let received = srv.join().unwrap();
    assert_eq!(
        received,
        vec![
            ControlMsg::UhidCreate {
                kind: HidDeviceKind::Keyboard
            },
            ControlMsg::UhidDestroy {
                kind: HidDeviceKind::Keyboard
            },
            ControlMsg::UhidInput {
                kind: HidDeviceKind::Keyboard,
                report: vec![0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
            },
        ]
    );
}

#[test]
fn issue_12_audio_config_roundtrip() {
    use box_proto::{AudioCodec, AudioDirection};

    fn read_msg(sock: &mut std::net::TcpStream) -> ControlMsg {
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr).unwrap();
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut frame = hdr.to_vec();
        frame.resize(8 + len, 0);
        sock.read_exact(&mut frame[8..]).unwrap();
        ControlMsg::decode_frame(&frame).unwrap()
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let request = read_msg(&mut sock);
        sock.write_all(&ControlMsg::Pong(0).encode_frame().unwrap())
            .unwrap();
        request
    });

    let mut client = RemoteClient::connect(addr).unwrap();
    client
        .set_audio_config(AudioDirection::Uplink, AudioCodec::Pcm16, 48_000, 2)
        .unwrap();
    assert_eq!(
        srv.join().unwrap(),
        ControlMsg::AudioConfig {
            direction: AudioDirection::Uplink,
            codec: AudioCodec::Pcm16,
            sample_rate: 48_000,
            channels: 2,
        }
    );
}

#[test]
fn issue_13_resolve_app_roundtrip() {
    fn read_msg(sock: &mut std::net::TcpStream) -> ControlMsg {
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr).unwrap();
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut frame = hdr.to_vec();
        frame.resize(8 + len, 0);
        sock.read_exact(&mut frame[8..]).unwrap();
        ControlMsg::decode_frame(&frame).unwrap()
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let request = read_msg(&mut sock);
        let reply = ControlMsg::AppResolved {
            package: "org.mozilla.firefox".to_owned(),
        };
        sock.write_all(&reply.encode_frame().unwrap()).unwrap();
        request
    });

    let mut client = RemoteClient::connect(addr).unwrap();
    assert_eq!(client.resolve_app("?firefox").unwrap(), "org.mozilla.firefox");
    assert_eq!(
        srv.join().unwrap(),
        ControlMsg::ResolveApp {
            name: "?firefox".to_owned()
        }
    );
}

#[test]
fn issue_15_inject_text_is_fire_and_forget() {
    fn read_msg(sock: &mut std::net::TcpStream) -> ControlMsg {
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr).unwrap();
        let len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut frame = hdr.to_vec();
        frame.resize(8 + len, 0);
        sock.read_exact(&mut frame[8..]).unwrap();
        ControlMsg::decode_frame(&frame).unwrap()
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        read_msg(&mut sock)
    });

    let mut client = RemoteClient::connect(addr).unwrap();
    client.inject_text("héllo").unwrap();
    client.flush().unwrap();
    assert_eq!(
        srv.join().unwrap(),
        ControlMsg::InjectText {
            text: "héllo".to_owned()
        }
    );
}
