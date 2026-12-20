#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const BOX: &str = env!("CARGO_BIN_EXE_box-adb");

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("box-adb-{label}-{}-{stamp:x}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn forwards_arguments_streams_and_status() {
    let dir = TempDir::new("forward");
    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\nprintf '%s\\n' \"$@\"\nprintf '\\000\\377'\ncat\nprintf '%s' 'stderr from adb' >&2\nexit 73\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(BOX)
        .env("BOX_ADB_ADB_PATH", fake_adb)
        .args([
            "-s",
            "serial with spaces",
            "shell",
            "printf '%s' 'two words'",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"stdin payload\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(73));
    assert_eq!(
        result.stdout,
        b"-s\nserial with spaces\nshell\nprintf '%s' 'two words'\n\0\xffstdin payload\n"
    );
    assert_eq!(result.stderr, b"stderr from adb");
}

#[test]
fn refuses_adapter_alias_pointing_back_to_itself() {
    let dir = TempDir::new("recursion");
    let recursive = dir.0.join("adb");
    symlink(BOX, &recursive).unwrap();
    let output = Command::new(BOX)
        .env("BOX_ADB_ADB_PATH", recursive)
        .arg("version")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("distinct from box-adb"));
}

#[test]
fn legacy_names_select_device_and_mcp_modes() {
    let dir = TempDir::new("legacy");
    let cli = dir.0.join("box-device-cli");
    symlink(BOX, &cli).unwrap();
    let output = Command::new(cli).arg("--version").output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("box-device-cli "));

    let mcp = dir.0.join("box-device-mcp");
    symlink(Path::new(BOX), &mcp).unwrap();
    let mut process = Command::new(mcp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n")
        .unwrap();
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("\"name\":\"box-device-mcp\""));
}

#[test]
fn resolves_alias_for_adb_passthrough_dash_s() {
    let dir = TempDir::new("alias-pass");
    let cfg_dir = dir.0.join(".config/box-remote");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(cfg_dir.join("devices.conf"), "pixel5=08101FDD4000BP\n").unwrap();

    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(BOX)
        .env("HOME", &dir.0)
        .env("BOX_ADB_ADB_PATH", fake_adb)
        .args(["-s", "pixel5", "shell", "echo", "hi"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "-s\n08101FDD4000BP\nshell\necho\nhi\n"
    );
}

#[test]
fn issue_alias_rewrite_does_not_corrupt_remote_shell_dash_s() {
    let dir = TempDir::new("alias-shell-safe");
    let cfg_dir = dir.0.join(".config/box-remote");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(cfg_dir.join("devices.conf"), "pixel5=08101FDD4000BP\n").unwrap();

    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(BOX)
        .env("HOME", &dir.0)
        .env("BOX_ADB_ADB_PATH", &fake_adb)
        .args(["-s", "pixel5", "shell", "grep", "-s", "pixel5", "/sdcard/log"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "-s\n08101FDD4000BP\nshell\ngrep\n-s\npixel5\n/sdcard/log\n",
        "leading -s alias should resolve, but -s pixel5 after subcommand must stay untouched"
    );
}

#[test]
fn issue_resolves_attached_dash_s_alias_for_adb_passthrough() {
    let dir = TempDir::new("alias-attached");
    let cfg_dir = dir.0.join(".config/box-remote");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(cfg_dir.join("devices.conf"), "pixel5=08101FDD4000BP\n").unwrap();

    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(BOX)
        .env("HOME", &dir.0)
        .env("BOX_ADB_ADB_PATH", &fake_adb)
        .args(["-spixel5", "shell", "echo", "hi"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("08101FDD4000BP"),
        "attached -spixel5 should resolve alias to serial, got: {stdout:?}"
    );
}

#[test]
fn issue_resolves_android_serial_env_alias_for_adb_passthrough() {
    let dir = TempDir::new("alias-env");
    let cfg_dir = dir.0.join(".config/box-remote");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(cfg_dir.join("devices.conf"), "pixel5=08101FDD4000BP\n").unwrap();

    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\nprintf '%s\\n' \"$ANDROID_SERIAL\"\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(BOX)
        .env("HOME", &dir.0)
        .env("ANDROID_SERIAL", "pixel5")
        .env("BOX_ADB_ADB_PATH", &fake_adb)
        .args(["shell", "echo", "hi"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "08101FDD4000BP",
        "ANDROID_SERIAL alias should be resolved before execing adb"
    );
}

#[test]
fn issue_scrcpy_symlink_selects_mirror_mode() {
    let dir = TempDir::new("scrcpy-symlink");
    let scrcpy = dir.0.join("scrcpy");
    symlink(BOX, &scrcpy).unwrap();

    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\necho FAKE_ADB_CALLED\nexit 99\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(&scrcpy)
        .env("BOX_ADB_ADB_PATH", &fake_adb)
        .arg("--help")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "scrcpy --help symlink should succeed in mirror mode, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("FAKE_ADB_CALLED") && stdout.contains("--max-size"),
        "scrcpy symlink should dispatch to mirror help, got: {stdout:?}"
    );
}

#[test]
fn issue_box_device_mcp_symlink_supports_help_without_blocking() {
    let dir = TempDir::new("mcp-help");
    let mcp = dir.0.join("box-device-mcp");
    symlink(BOX, &mcp).unwrap();

    let output = Command::new(&mcp)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("MCP") || stdout.contains("mcp"),
        "box-device-mcp --help should print MCP help, got: {stdout:?}"
    );
}

#[test]
fn issue_serial_equals_before_device_and_mirror_routes_correctly() {
    let dir = TempDir::new("serial-eq");
    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\necho FAKE_ADB_CALLED\nexit 99\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();

    let dev_out = Command::new(BOX)
        .env("BOX_ADB_ADB_PATH", &fake_adb)
        .args(["--serial=pixel5", "device", "--help"])
        .output()
        .unwrap();
    assert!(
        dev_out.status.success(),
        "box-adb --serial=pixel5 device --help should route to device mode, stderr: {}",
        String::from_utf8_lossy(&dev_out.stderr)
    );

    let mir_out = Command::new(BOX)
        .env("BOX_ADB_ADB_PATH", &fake_adb)
        .args(["--serial=pixel5", "mirror", "--help"])
        .output()
        .unwrap();
    assert!(
        mir_out.status.success(),
        "box-adb --serial=pixel5 mirror --help should route to mirror mode, stderr: {}",
        String::from_utf8_lossy(&mir_out.stderr)
    );
}

#[test]
fn issue_box_adb_help_flushes_box_help_when_piped() {
    let dir = TempDir::new("help-flush");
    let fake_adb = dir.0.join("adb");
    fs::write(&fake_adb, "#!/bin/sh\necho FAKE_ADB_HELP\n").unwrap();
    fs::set_permissions(&fake_adb, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(BOX)
        .env("BOX_ADB_ADB_PATH", &fake_adb)
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("box-adb") && stdout.contains("FAKE_ADB_HELP"),
        "piped box-adb --help must flush box_help() before execing adb, got: {stdout:?}"
    );
}

#[test]
fn issue_mcp_and_agent_info_accept_help_subcommand() {
    let mcp_out = Command::new(BOX).args(["mcp", "help"]).output().unwrap();
    assert!(
        mcp_out.status.success(),
        "box-adb mcp help should succeed, stderr: {}",
        String::from_utf8_lossy(&mcp_out.stderr)
    );

    let info_out = Command::new(BOX).args(["agent-info", "help"]).output().unwrap();
    assert!(
        info_out.status.success(),
        "box-adb agent-info help should succeed, stderr: {}",
        String::from_utf8_lossy(&info_out.stderr)
    );
}

#[test]
fn issue_mirror_version_prints_version_without_launching_gui() {
    let output = Command::new(BOX)
        .args(["mirror", "--version"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "box-adb mirror --version should exit 0, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("box-mirror") || stdout.contains("box-adb"),
        "box-adb mirror --version should print version, got: {stdout:?}"
    );
}

#[test]
fn pkg1_global_dash_h_p_l_before_device_honors_custom_adb_server_and_validates_port() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        for _ in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            let mut len_buf = [0u8; 4];
            s.read_exact(&mut len_buf).unwrap();
            let len = usize::from_str_radix(std::str::from_utf8(&len_buf).unwrap(), 16).unwrap();
            let mut req = vec![0u8; len];
            s.read_exact(&mut req).unwrap();
            let body = "SER123\tdevice\tmodel:Mock\n";
            let reply = format!("OKAY{:04x}{body}", body.len());
            s.write_all(reply.as_bytes()).unwrap();
        }
    });

    // 1. -H + -P must override an inherited bogus ADB_SERVER_SOCKET.
    let out1 = Command::new(BOX)
        .env("ADB_SERVER_SOCKET", "tcp:127.0.0.1:1")
        .args(["-H", "127.0.0.1", "-P", &port.to_string(), "device", "devices"])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "box-adb -H 127.0.0.1 -P {port} device devices should succeed, stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(String::from_utf8_lossy(&out1.stdout).contains("SER123"));

    // 2. -L tcp:host:port must connect to that socket.
    let out2 = Command::new(BOX)
        .env("ADB_SERVER_SOCKET", "tcp:127.0.0.1:1")
        .args(["-L", &format!("tcp:127.0.0.1:{port}"), "device", "devices"])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "box-adb -L tcp:127.0.0.1:{port} device devices should succeed, stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert!(String::from_utf8_lossy(&out2.stdout).contains("SER123"));

    srv.join().unwrap();

    // 3. Invalid -P port must error explicitly rather than silently falling back to 5037.
    let bad = Command::new(BOX)
        .args(["-P", "notaport", "device", "devices"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        stderr.contains("port") || stderr.contains("notaport"),
        "invalid -P should report clear port error, got: {stderr:?}"
    );
}

#[test]
fn pkg1_cli_forward_and_reverse_no_rebind_send_norebind_over_wire() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    let read_req = |s: &mut std::net::TcpStream| -> String {
        let mut len_buf = [0u8; 4];
        s.read_exact(&mut len_buf).unwrap();
        let len = usize::from_str_radix(std::str::from_utf8(&len_buf).unwrap(), 16).unwrap();
        let mut req = vec![0u8; len];
        s.read_exact(&mut req).unwrap();
        String::from_utf8(req).unwrap()
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        let mut seen = Vec::new();
        // Command 1: device forward --no-rebind -> host:devices-l + host-serial:SER:forward:norebind:...
        let (mut s1, _) = listener.accept().unwrap();
        let _ = read_req(&mut s1);
        let body = "SER\tdevice\n";
        s1.write_all(format!("OKAY{:04x}{body}", body.len()).as_bytes())
            .unwrap();

        let (mut s2, _) = listener.accept().unwrap();
        seen.push(read_req(&mut s2));
        s2.write_all(b"OKAYOKAY").unwrap();

        // Command 2: device reverse --no-rebind -> host:devices-l + host:transport:SER + reverse:forward:norebind:...
        let (mut s3, _) = listener.accept().unwrap();
        let _ = read_req(&mut s3);
        s3.write_all(format!("OKAY{:04x}{body}", body.len()).as_bytes())
            .unwrap();

        let (mut s4, _) = listener.accept().unwrap();
        let _ = read_req(&mut s4);
        s4.write_all(b"OKAY").unwrap();
        seen.push(read_req(&mut s4));
        s4.write_all(b"OKAYOKAY").unwrap();

        seen
    });

    let fwd = Command::new(BOX)
        .args([
            "-P",
            &port.to_string(),
            "-s",
            "SER",
            "device",
            "forward",
            "--no-rebind",
            "tcp:8080",
            "tcp:8080",
        ])
        .output()
        .unwrap();
    assert!(
        fwd.status.success(),
        "forward --no-rebind failed: {}",
        String::from_utf8_lossy(&fwd.stderr)
    );

    let rev = Command::new(BOX)
        .args([
            "-P",
            &port.to_string(),
            "-s",
            "SER",
            "device",
            "reverse",
            "--no-rebind",
            "tcp:9090",
            "tcp:9090",
        ])
        .output()
        .unwrap();
    assert!(
        rev.status.success(),
        "reverse --no-rebind failed: {}",
        String::from_utf8_lossy(&rev.stderr)
    );

    let seen = srv.join().unwrap();
    assert_eq!(seen[0], "host-serial:SER:forward:norebind:tcp:8080;tcp:8080");
    assert_eq!(seen[1], "reverse:forward:norebind:tcp:9090;tcp:9090");
}

#[test]
fn opt_step1_init_scripts_cover_zsh_bash_and_powershell() {
    for (sh, needle) in [
        ("zsh", "zmodload zsh/net/tcp"),
        ("bash", "/dev/tcp/127.0.0.1"),
        ("powershell", "System.Net.Sockets.TcpClient"),
    ] {
        let out = Command::new(BOX).args(["init", sh]).output().unwrap();
        assert!(
            out.status.success(),
            "box-adb init {sh} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(needle),
            "init {sh} missing {needle:?}, got: {stdout}"
        );
    }
    let bad = Command::new(BOX).args(["init", "fish"]).output().unwrap();
    assert!(!bad.status.success());
}

#[test]
fn opt_step1_daemon_loop_handles_ping_auth_version_devices_and_stop() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    // Spin up a mock ADB server returning one device on host:devices-l.
    let adb_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let adb_port = adb_listener.local_addr().unwrap().port();
    let _adb_srv = thread::spawn(move || {
        while let Ok((mut s, _)) = adb_listener.accept() {
            let mut len_buf = [0u8; 4];
            if s.read_exact(&mut len_buf).is_err() {
                continue;
            }
            let Ok(len) = usize::from_str_radix(std::str::from_utf8(&len_buf).unwrap_or(""), 16)
            else {
                continue;
            };
            let mut req = vec![0u8; len];
            if s.read_exact(&mut req).is_err() {
                continue;
            }
            let body = "MOCKSER99\tdevice\tmodel:Pixel\n";
            let _ = s.write_all(format!("OKAY{:04x}{body}", body.len()).as_bytes());
        }
    });

    let dir = TempDir::new("daemon-e2e");
    let mut daemon = Command::new(BOX)
        .env("HOME", &dir.0)
        .env("ADB_SERVER_SOCKET", format!("tcp:127.0.0.1:{adb_port}"))
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let info_path = dir.0.join(".config/box-remote/daemon.info");
    let mut info = None;
    for _ in 0..160 {
        if let Some(parsed) = box_device_cli::daemon::read_daemon_info(&info_path) {
            info = Some(parsed);
            break;
        }
        if let Ok(Some(st)) = daemon.try_wait() {
            let mut err = String::new();
            if let Some(mut se) = daemon.stderr.take() {
                let _ = se.read_to_string(&mut err);
            }
            panic!("daemon exited early ({st}): {err}");
        }
        thread::sleep(std::time::Duration::from_millis(50));
    }
    let (port, token, _pid) = info.expect("daemon should publish daemon.info");

    // 1. Unauthorized token must fail.
    let (_, err_unauth, code_unauth) =
        box_device_cli::daemon::send_daemon_command(port, "wrong-token", ".", &["__PING__"])
            .unwrap();
    assert_ne!(code_unauth, 0);
    assert!(err_unauth.contains("unauthorized"));

    // 2. Valid __PING__ and --box-version.
    let (pong, _, code) =
        box_device_cli::daemon::send_daemon_command(port, &token, ".", &["__PING__"]).unwrap();
    assert_eq!(code, 0);
    assert_eq!(pong.trim(), "PONG");

    let (ver, _, code) =
        box_device_cli::daemon::send_daemon_command(port, &token, ".", &["--box-version"])
            .unwrap();
    assert_eq!(code, 0);
    assert!(ver.starts_with("box-adb "));

    // 3. Cached RAM `device devices` returns MOCKSER99 without failing.
    let (devs, _, code) =
        box_device_cli::daemon::send_daemon_command(port, &token, ".", &["device", "devices"])
            .unwrap();
    assert_eq!(code, 0);
    assert!(devs.contains("MOCKSER99"), "got: {devs:?}");

    // 3b. Daemon handles `device alias list` and `device --direct-usb devices`.
    let (_, alias_err, alias_code) = box_device_cli::daemon::send_daemon_command(
        port,
        &token,
        ".",
        &["device", "alias", "list"],
    )
    .unwrap();
    assert_eq!(alias_code, 0, "daemon alias list failed: {alias_err}");

    let (_, usb_err, usb_code) = box_device_cli::daemon::send_daemon_command(
        port,
        &token,
        ".",
        &["device", "--direct-usb", "devices"],
    )
    .unwrap();
    assert_eq!(usb_code, 0, "daemon --direct-usb devices failed: {usb_err}");

    // 4. Clean shutdown via __STOP__.
    let (stopped, _, code) =
        box_device_cli::daemon::send_daemon_command(port, &token, ".", &["__STOP__"]).unwrap();
    assert_eq!(code, 0);
    assert_eq!(stopped.trim(), "STOPPED");
    let status = daemon.wait().unwrap();
    assert!(status.success());
}

#[cfg(target_os = "macos")]
#[test]
fn opt_step2_box_adb_does_not_link_gui_gpu_audio_frameworks() {
    let out = Command::new("otool").args(["-L", BOX]).output().unwrap();
    assert!(out.status.success());
    let libs = String::from_utf8_lossy(&out.stdout);
    for forbidden in [
        "AppKit.framework",
        "Cocoa.framework",
        "Metal.framework",
        "QuartzCore.framework",
        "VideoToolbox.framework",
        "CoreAudio.framework",
        "AudioUnit.framework",
    ] {
        assert!(
            !libs.contains(forbidden),
            "decoupled box-adb CLI must NOT link {forbidden}, otool -L:\n{libs}"
        );
    }
}

#[test]
fn opt_step3_shm_jpeg_fast_path_and_direct_usb_devices() {
    // 1. SHM screenshot fast-path: publish a 4x4 frame and verify JPEG encoding succeeds.
    let serial = format!("SHMTEST{}", std::process::id());
    let path = box_device_proto::shm::shm_frame_path(&serial);
    let pixels = vec![0x0012_3456u32; 16];
    box_device_proto::shm::write_shm_frame(&path, 4, 4, &pixels).unwrap();
    let (w, h, jpeg) =
        box_device_cli::shm::read_fresh_jpeg(&serial, 5_000).expect("SHM JPEG fast path");
    assert_eq!((w, h), (4, 4));
    assert!(jpeg.starts_with(&[0xFF, 0xD8]), "valid JPEG SOI marker");
    let _ = fs::remove_file(&path);

    // 2. --direct-usb devices works even with an unreachable ADB server port.
    let out = Command::new(BOX)
        .env("ADB_SERVER_SOCKET", "tcp:127.0.0.1:1")
        .args(["device", "--direct-usb", "devices"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "box-adb device --direct-usb devices must bypass ADB server 5037, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
