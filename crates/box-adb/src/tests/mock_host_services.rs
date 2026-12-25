//! Mock-server tests for host services, PTY shell options and streaming exec-out.

use super::read_adb_req;
use crate::{
    AdbClient, HostSelector, HostTransport, ShellOptions, WaitOptions, WaitState, encode_frame,
};
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

fn read_shell_packet(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut hdr = [0u8; 5];
    stream.read_exact(&mut hdr).unwrap();
    let len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).unwrap();
    (hdr[0], payload)
}

fn write_shell_packet(stream: &mut TcpStream, id: u8, payload: &[u8]) {
    stream.write_all(&[id]).unwrap();
    stream
        .write_all(&(payload.len() as u32).to_le_bytes())
        .unwrap();
    stream.write_all(payload).unwrap();
}

fn serve_query(service: &'static str, response: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_adb_req(&mut stream), service);
        stream.write_all(b"OKAY").unwrap();
        stream
            .write_all(format!("{:04x}{response}", response.len()).as_bytes())
            .unwrap();
    });
    (addr.to_string(), handle)
}

#[test]
fn host_queries_use_serial_and_transport_prefixes() {
    struct QueryCase {
        selector: HostSelector,
        service: &'static str,
        response: &'static str,
        call: fn(&AdbClient, &HostSelector) -> String,
    }
    let cases = vec![
        QueryCase {
            selector: HostSelector::any(),
            service: "host:get-state",
            response: "device",
            call: |c, s| c.get_state(s).unwrap(),
        },
        QueryCase {
            selector: HostSelector::serial("SER"),
            service: "host-serial:SER:get-serialno",
            response: "SER",
            call: |c, s| c.get_serialno(s).unwrap(),
        },
        QueryCase {
            selector: HostSelector {
                serial: None,
                transport: HostTransport::Usb,
            },
            service: "host-usb:get-devpath",
            response: "usb:1-1",
            call: |c, s| c.get_devpath(s).unwrap(),
        },
        QueryCase {
            selector: HostSelector {
                serial: None,
                transport: HostTransport::Local,
            },
            service: "host-local:get-state",
            response: "device",
            call: |c, s| c.get_state(s).unwrap(),
        },
    ];
    for QueryCase {
        selector,
        service,
        response,
        call,
    } in cases
    {
        let (addr, server) = serve_query(service, response);
        let client = AdbClient::new(addr).unwrap();
        assert_eq!(call(&client, &selector), response, "{service}");
        server.join().unwrap();
    }
}

#[test]
fn mdns_services_queries_the_host_service() {
    let response = "adb-R58M12345AB-xY9zQ1\t_adb-tls-connect._tcp\t192.168.1.10:37000\n\
                    adb-R58M12345AB-xY9zQ1\t_adb-tls-pairing._tcp\t192.168.1.10:37001\n";
    let (addr, server) = serve_query("host:mdns:services", response);
    let client = AdbClient::new(addr).unwrap();
    assert_eq!(client.mdns_services().unwrap(), response);
    server.join().unwrap();
}

#[test]
fn mdns_check_queries_the_host_service() {
    let response = "mdns daemon version [Openscreen discovery 0.0.0]";
    let (addr, server) = serve_query("host:mdns:check", response);
    let client = AdbClient::new(addr).unwrap();
    assert_eq!(client.mdns_check().unwrap(), response);
    server.join().unwrap();
}

fn watcher_server(frames: &'static [&'static str]) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_adb_req(&mut stream), "host:track-devices-l");
        stream.write_all(b"OKAY").unwrap();
        for frame in frames {
            stream.write_all(&encode_frame(frame).unwrap()).unwrap();
        }
    });
    (addr.to_string(), handle)
}

#[test]
fn wait_for_device_reuses_the_device_watcher() {
    let (addr, server) = watcher_server(&[
        "emulator-5554 device\n",
        "SER_A offline usb:1\n",
        "SER_A device usb:1\n",
    ]);
    let client = AdbClient::new(addr).unwrap();
    client
        .wait_for(&WaitOptions {
            selector: HostSelector {
                serial: None,
                transport: HostTransport::Usb,
            },
            state: WaitState::Device,
        })
        .unwrap();
    server.join().unwrap();
}

#[test]
fn wait_for_matches_recovery_and_disconnect() {
    let (addr, server) = watcher_server(&["SER_A device usb:1\n", "SER_A recovery usb:1\n"]);
    let client = AdbClient::new(addr).unwrap();
    client
        .wait_for(&WaitOptions {
            selector: HostSelector::serial("SER_A"),
            state: WaitState::Recovery,
        })
        .unwrap();
    server.join().unwrap();

    let (addr, server) = watcher_server(&["SER_A device usb:1\n", ""]);
    let client = AdbClient::new(addr).unwrap();
    client
        .wait_for(&WaitOptions {
            selector: HostSelector::serial("SER_A"),
            state: WaitState::Disconnect,
        })
        .unwrap();
    server.join().unwrap();
}

#[test]
fn shell_v2_with_options_sends_pty_and_forwards_stdin() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_adb_req(&mut stream), "host:transport:SER");
        stream.write_all(b"OKAY").unwrap();
        assert_eq!(
            read_adb_req(&mut stream),
            "shell,v2,TERM=xterm-256color,pty:interactive"
        );
        stream.write_all(b"OKAY").unwrap();
        assert_eq!(read_shell_packet(&mut stream), (0, b"hello".to_vec()));
        assert_eq!(read_shell_packet(&mut stream), (4, Vec::new()));
        write_shell_packet(&mut stream, 1, b"out");
        write_shell_packet(&mut stream, 2, b"err");
        write_shell_packet(&mut stream, 3, &[7]);
    });

    let client = AdbClient::new(addr).unwrap();
    let options = ShellOptions {
        pty: true,
        term: Some("xterm-256color".to_owned()),
        close_stdin: false,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = client
        .shell_v2_with_options(
            "SER",
            "interactive",
            &options,
            Some(Box::new(Cursor::new(b"hello".to_vec()))),
            &mut stdout,
            &mut stderr,
        )
        .unwrap();
    assert_eq!(code, Some(7));
    assert_eq!(stdout, b"out");
    assert_eq!(stderr, b"err");
    server.join().unwrap();
}

#[test]
fn shell_v2_with_options_close_stdin_sends_the_close_packet() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_adb_req(&mut stream), "host:transport:SER");
        stream.write_all(b"OKAY").unwrap();
        assert_eq!(read_adb_req(&mut stream), "shell,v2,TERM=dumb,raw:cat");
        stream.write_all(b"OKAY").unwrap();
        assert_eq!(read_shell_packet(&mut stream), (4, Vec::new()));
        write_shell_packet(&mut stream, 3, &[0]);
    });

    let client = AdbClient::new(addr).unwrap();
    let options = ShellOptions {
        pty: false,
        term: Some("dumb".to_owned()),
        close_stdin: true,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = client
        .shell_v2_with_options("SER", "cat", &options, None, &mut stdout, &mut stderr)
        .unwrap();
    assert_eq!(code, Some(0));
    server.join().unwrap();
}

#[test]
fn exec_out_stream_preserves_binary_bytes() {
    let payload: Vec<u8> = (0u8..=255).chain([0, 10, 13, 10, 0xff]).collect();
    let expected = payload.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_adb_req(&mut stream), "host:transport:SER");
        stream.write_all(b"OKAY").unwrap();
        assert_eq!(read_adb_req(&mut stream), "exec:tar -c /data");
        stream.write_all(b"OKAY").unwrap();
        stream.write_all(&payload).unwrap();
    });

    let client = AdbClient::new(addr).unwrap();
    let mut out = Vec::new();
    client
        .exec_out_stream("SER", "tar -c /data", &mut out)
        .unwrap();
    assert_eq!(out, expected);
    server.join().unwrap();
}
