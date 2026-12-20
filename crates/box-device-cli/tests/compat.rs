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
