//! CLI compatibility tests for host services, `exec-out` and shell PTY flags.

use super::*;

/// One connection: the requests expected in order and the bytes to answer each.
type Connection = Vec<(&'static str, Vec<u8>)>;

fn okay() -> Vec<u8> {
    b"OKAY".to_vec()
}

fn okay_string(value: &str) -> Vec<u8> {
    let mut out = okay();
    out.extend_from_slice(format!("{:04x}", value.len()).as_bytes());
    out.extend_from_slice(value.as_bytes());
    out
}

fn device_frame(payload: &str) -> Vec<u8> {
    let mut out = okay();
    out.extend_from_slice(format!("{:04x}", payload.len()).as_bytes());
    out.extend_from_slice(payload.as_bytes());
    out
}

fn exit_packet(code: u8) -> Vec<u8> {
    vec![3, 1, 0, 0, 0, code]
}

/// Serve `script` connections; probe connections without a request are skipped.
fn serve_script(listener: TcpListener, script: Vec<Connection>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for connection in script {
            let (mut stream, first) = accept_adb_request(&listener);
            let mut request = first;
            for (index, (expected, response)) in connection.iter().enumerate() {
                if index > 0 {
                    request = read_adb_request(&mut stream).expect("ADB request");
                }
                assert_eq!(&request, expected);
                stream.write_all(response).unwrap();
            }
        }
    })
}

fn run_box(home: &TempDir, socket: &str, args: &[&str]) -> std::process::Output {
    Command::new(BOX)
        .env("HOME", &home.0)
        .env("ADB_SERVER_SOCKET", socket)
        .env("TERM", "dumb")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn host_queries_match_adb_prefixes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("tcp:{}", listener.local_addr().unwrap());
    let server = serve_script(
        listener,
        vec![
            vec![("host:get-state", okay_string("device"))],
            vec![("host-serial:SER123:get-state", okay_string("device"))],
            vec![("host-usb:get-state", okay_string("offline"))],
            vec![("host:get-serialno", okay_string("SER123"))],
            vec![("host:get-devpath", okay_string("usb:1-1"))],
        ],
    );
    let home = TempDir::new("host-queries");
    let cfg = home.0.join(".config/box-adb");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("devices.conf"), "pixel5=SER123\n").unwrap();

    let cases = [
        (&["get-state"][..], "device\n"),
        (&["-s", "pixel5", "get-state"][..], "device\n"),
        (&["-d", "get-state"][..], "offline\n"),
        (&["get-serialno"][..], "SER123\n"),
        (&["get-devpath"][..], "usb:1-1\n"),
    ];
    for (args, expected) in cases {
        let output = run_box(&home, &socket, args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            expected,
            "{args:?}"
        );
    }
    server.join().unwrap();
}

#[test]
fn wait_for_uses_the_device_watcher_and_chains() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("tcp:{}", listener.local_addr().unwrap());
    let server = serve_script(
        listener,
        vec![
            vec![(
                "host:track-devices-l",
                device_frame("emulator-5554 device\nSER123 device usb:1\n"),
            )],
            vec![(
                "host:track-devices-l",
                device_frame("WIFI:5555 device\nSER123 recovery usb:1\n"),
            )],
            vec![(
                "host:track-devices-l",
                device_frame("SER123 device usb:1\n"),
            )],
            vec![("host-serial:SER123:get-state", okay_string("device"))],
        ],
    );
    let home = TempDir::new("wait-for");

    let output = run_box(&home, &socket, &["wait-for-device"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_box(&home, &socket, &["-s", "SER123", "wait-for-recovery"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_box(
        &home,
        &socket,
        &["-s", "SER123", "wait-for-device", "get-state"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "device\n");
    server.join().unwrap();
}

#[test]
fn exec_out_streams_binary_without_translation() {
    let payload: Vec<u8> = (0u8..=255).chain([13, 10, 0, 10]).collect();
    let mut exec_response = okay();
    exec_response.extend_from_slice(&payload);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("tcp:{}", listener.local_addr().unwrap());
    let server = serve_script(
        listener,
        vec![
            vec![("host:devices-l", okay_string("SER123\tdevice usb:1\n"))],
            vec![
                ("host:transport:SER123", okay()),
                ("exec:cat /data/blob", exec_response),
            ],
        ],
    );
    let home = TempDir::new("exec-out");

    let output = run_box(
        &home,
        &socket,
        &["-s", "SER123", "exec-out", "cat", "/data/blob"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, payload);
    server.join().unwrap();
}

#[test]
fn shell_pty_flags_reach_the_device() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("tcp:{}", listener.local_addr().unwrap());
    let server = serve_script(
        listener,
        vec![
            vec![("host:devices-l", okay_string("SER123\tdevice usb:1\n"))],
            vec![
                ("host:transport:SER123", okay()),
                ("shell,v2,TERM=dumb,raw:echo hi", {
                    let mut response = okay();
                    response.extend_from_slice(&exit_packet(0));
                    response
                }),
            ],
            vec![("host:devices-l", okay_string("SER123\tdevice usb:1\n"))],
            vec![
                ("host:transport:SER123", okay()),
                ("shell,v2,TERM=dumb,pty:echo hi", {
                    let mut response = okay();
                    response.extend_from_slice(&exit_packet(0));
                    response
                }),
            ],
        ],
    );
    let home = TempDir::new("shell-flags");

    let output = run_box(
        &home,
        &socket,
        &["-s", "SER123", "shell", "-T", "echo", "hi"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_box(
        &home,
        &socket,
        &["-s", "SER123", "shell", "-t", "-t", "echo", "hi"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.join().unwrap();
}

#[test]
fn mdns_services_matches_adb_output() {
    let services = "adb-R58M12345AB-xY9zQ1\t_adb-tls-connect._tcp\t192.168.1.10:37000\n\
                    adb-R58M12345AB-xY9zQ1\t_adb-tls-pairing._tcp\t192.168.1.10:37001\n";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("tcp:{}", listener.local_addr().unwrap());
    let server = serve_script(
        listener,
        vec![vec![("host:mdns:services", okay_string(services))]],
    );
    let home = TempDir::new("mdns-services");

    let output = run_box(&home, &socket, &["mdns", "services"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("List of discovered mdns services\n{services}\n")
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.join().unwrap();
}

#[test]
fn mdns_services_prints_only_the_header_when_nothing_is_advertised() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("tcp:{}", listener.local_addr().unwrap());
    let server = serve_script(
        listener,
        vec![vec![("host:mdns:services", okay_string(""))]],
    );
    let home = TempDir::new("mdns-services-empty");

    let output = run_box(&home, &socket, &["mdns", "services"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "List of discovered mdns services\n\n"
    );
    server.join().unwrap();
}

#[test]
fn mdns_check_matches_adb_output() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = format!("tcp:{}", listener.local_addr().unwrap());
    let server = serve_script(
        listener,
        vec![vec![(
            "host:mdns:check",
            okay_string("mdns daemon version [Openscreen discovery 0.0.0]"),
        )]],
    );
    let home = TempDir::new("mdns-check");

    let output = run_box(&home, &socket, &["mdns", "check"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "mdns daemon version [Openscreen discovery 0.0.0]\n"
    );
    server.join().unwrap();
}
