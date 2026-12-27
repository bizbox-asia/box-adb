//! Legacy entry points kept for compatibility.

use std::env;
use std::path::Path;
use std::thread;

use box_adb::AdbClient;

use std::process;

use crate::args::MirrorArgs;
use crate::entry::run_with_prog;
use crate::device::push_if_needed;

pub(crate) fn start_legacy(
    adb: &AdbClient,
    serial: &str,
    opts: &MirrorArgs,
) -> Result<(box_adb::ForwardLease, box_adb::ForwardLease, Option<box_adb::ForwardLease>), String> {
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_owned());
    let cfg_dex = std::path::PathBuf::from(&home).join(".config/box-adb/classes.dex");
    let cfg_so = std::path::PathBuf::from(&home).join(".config/box-adb/libbox_agent.so");
    let dex_local = [
        Path::new("target/box-agent/classes.dex").to_path_buf(),
        cfg_dex,
    ]
    .into_iter()
    .find(|p| p.exists())
    .ok_or("classes.dex not found")?;
    let so_local = [
        Path::new("target/aarch64-linux-android/release/libbox_agent.so").to_path_buf(),
        cfg_so,
    ]
    .into_iter()
    .find(|p| p.exists())
    .ok_or("libbox_agent.so not found")?;
    push_if_needed(adb, serial, &dex_local, "/data/local/tmp/classes.dex", 0o644)?;
    push_if_needed(adb, serial, &so_local, "/data/local/tmp/libbox_agent.so", 0o755)?;

    let _ = adb.shell(serial, "pkill -f '[c]om.bizbox.boxagent.Server' || true");
    let ctrl_lease = adb
        .acquire_forward(serial, Some(27183), "localabstract:pixel5_remote_ctrl")
        .map_err(|e| e.to_string())?;
    let vid_lease = adb
        .acquire_forward(serial, Some(27184), "localabstract:pixel5_remote_vid")
        .map_err(|e| e.to_string())?;
    let aud_lease = if !opts.no_audio {
        adb.acquire_forward(serial, Some(27185), "localabstract:pixel5_remote_aud").ok()
    } else {
        None
    };

    let adb_bg = adb.clone();
    let serial_bg = serial.to_owned();
    let max_size = opts.max_size;
    let aud_arg_owned = if opts.no_audio { "" } else { "pixel5_remote_aud" }.to_owned();
    thread::spawn(move || {
        let _ = adb_bg.shell_long_lived(
            &serial_bg,
            &format!(
                "CLASSPATH=/data/local/tmp/classes.dex app_process / com.bizbox.boxagent.Server /data/local/tmp/libbox_agent.so pixel5_remote_ctrl pixel5_remote_vid '{aud_arg_owned}' {max_size}"
            ),
        );
    });

    Ok((ctrl_lease, vid_lease, aud_lease))
}

pub fn run_legacy() {
    let args: Vec<String> = env::args().skip(1).collect();
    // Peek at the raw arguments so --pause-on-exit also works after a parse error.
    let pause = crate::args::requested_pause_on_exit(&args);
    let result = run_with_prog("box-mirror", &args);
    if let Err(error) = &result {
        eprintln!("Error: {error}");
    }
    if pause.should_pause(result.is_err()) {
        eprintln!("Press Enter to exit...");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
    if result.is_err() {
        process::exit(1);
    }
}
