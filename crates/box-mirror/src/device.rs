//! Device-side helpers: file push and screen geometry.

use std::fs;
use std::path::Path;

use box_adb::AdbClient;
use box_adb::usb::UsbAdbDeviceInfo;
use box_proto::DisplayDescriptor;

/// Pick the directly attached USB ADB device serial, optionally constrained to `requested`.
/// Used as a fallback when the ADB server device list is ambiguous or misses the target.
pub(crate) fn select_usb_adb_target(
    devices: &[UsbAdbDeviceInfo],
    requested: Option<&str>,
) -> Result<String, String> {
    let mut serials: Vec<&str> = devices
        .iter()
        .filter_map(|device| device.serial.as_deref())
        .collect();
    serials.sort_unstable();
    serials.dedup();
    if serials.is_empty() {
        return Err("No USB device found".to_owned());
    }
    if let Some(requested) = requested {
        if serials.contains(&requested) {
            return Ok(requested.to_owned());
        }
        return Err(format!(
            "Could not find USB device {requested} (attached: {})",
            serials.join(", ")
        ));
    }
    match serials.as_slice() {
        [single] => Ok((*single).to_owned()),
        multiple => Err(format!(
            "Multiple ({}) USB devices found: {}; select one with -s (--serial)",
            multiple.len(),
            multiple.join(", ")
        )),
    }
}

/// Format devices returned by the agent as scrcpy/adb-compatible display list text.
pub(crate) fn format_display_list(displays: &[DisplayDescriptor]) -> String {
    let mut out = String::from("List of displays:");
    if displays.is_empty() {
        out.push_str("\n    (none)");
        return out;
    }
    for display in displays {
        out.push_str(&format!(
            "\n    --display-id={}    ({}x{}",
            display.id, display.width, display.height
        ));
        if display.dpi > 1 {
            out.push_str(&format!(" {}dpi", display.dpi));
        }
        if !display.kind.is_empty() && display.kind != "unknown" {
            out.push_str(&format!(", {}", display.kind));
        }
        if !display.name.is_empty() {
            out.push_str(&format!(", \"{}\"", display.name));
        }
        out.push(')');
    }
    out
}

pub(crate) fn push_if_needed(adb: &AdbClient, serial: &str, local: &Path, remote: &str, mode: u32) -> Result<(), String> {
    let data = fs::read(local).map_err(|e| format!("read {}: {e}", local.display()))?;
    if let Ok(Some((_m, size, _mt))) = adb.sync_stat(serial, remote)
        && size as usize == data.len()
    {
        return Ok(());
    }
    adb.sync_send(serial, remote, mode, 1_700_000_000, &data)
        .map_err(|e| format!("sync_send {remote}: {e}"))
}

pub(crate) fn query_wm_size(adb: &AdbClient, serial: &str, display_id: Option<i32>) -> (f32, f32) {
    let command = match display_id {
        Some(id) if id > 0 => format!("wm size -d {id}"),
        _ => "wm size".to_owned(),
    };
    if let Ok(out) = adb.shell(serial, &command) {
        for line in out.lines().rev() {
            if let Some(dim) = line.split(':').nth(1)
                && let Some((w, h)) = dim.trim().split_once('x')
                && let (Ok(pw), Ok(ph)) = (w.parse::<f32>(), h.parse::<f32>())
            {
                return (pw, ph);
            }
        }
    }
    (1080.0, 2340.0)
}
