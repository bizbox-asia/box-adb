//! Device listing, selection and alias resolution.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceState {
    Device,
    Offline,
    Unauthorized,
    Other(String),
}

impl DeviceState {
    fn parse(s: &str) -> Self {
        match s {
            "device" => Self::Device,
            "offline" => Self::Offline,
            "unauthorized" => Self::Unauthorized,
            other => Self::Other(other.to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub serial: String,
    pub state: DeviceState,
    pub product: Option<String>,
    pub model: Option<String>,
    pub device: Option<String>,
    pub transport: String,
    pub transport_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetError {
    NoDevice,
    Ambiguous(Vec<String>),
    NotFound(String),
    Offline(String),
    Unauthorized(String),
    DuplicateAlias(String),
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDevice => write!(f, "no authorized ADB device found"),
            Self::Ambiguous(devs) => {
                write!(f, "multiple devices online ({}); specify serial or alias", devs.join(", "))
            }
            Self::NotFound(t) => write!(f, "device '{t}' not found"),
            Self::Offline(t) => write!(f, "device '{t}' is offline"),
            Self::Unauthorized(t) => write!(f, "device '{t}' is unauthorized (accept USB debugging RSA prompt)"),
            Self::DuplicateAlias(a) => write!(f, "duplicate device alias '{a}' in devices.conf"),
        }
    }
}

impl std::error::Error for TargetError {}

pub fn default_alias_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| if cfg!(windows) { std::env::var_os("USERPROFILE") } else { None })
        .unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".config/box-adb/devices.conf")
}

/// Parse `alias=serial` lines, detecting duplicate alias definitions.
pub fn parse_aliases_checked(raw: &str) -> Result<BTreeMap<String, String>, TargetError> {
    let mut map = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((alias, serial)) = line.split_once('=') {
            let a = alias.trim().to_owned();
            if !seen.insert(a.clone()) {
                return Err(TargetError::DuplicateAlias(a));
            }
            map.insert(a, serial.trim().to_owned());
        }
    }
    Ok(map)
}

pub fn load_aliases_checked(path: &Path) -> Result<BTreeMap<String, String>, TargetError> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Ok(BTreeMap::new());
    };
    parse_aliases_checked(&raw)
}

/// Resolve an explicit serial/alias or auto-select when exactly one device is online.
pub fn resolve_target(
    devices: &[DeviceInfo],
    aliases: &BTreeMap<String, String>,
    explicit: Option<&str>,
) -> Result<String, TargetError> {
    resolve_target_inner(devices, aliases, explicit, None)
}

fn resolve_target_inner(
    devices: &[DeviceInfo],
    aliases: &BTreeMap<String, String>,
    explicit: Option<&str>,
    transport: Option<crate::host::HostTransport>,
) -> Result<String, TargetError> {
    if let Some(target) = explicit {
        let resolved_serial = aliases.get(target).map(String::as_str).unwrap_or(target);
        // Prefer a matching device that is actually online: the same phone can be
        // listed twice (for example an offline USB entry plus an online mDNS entry),
        // and an offline exact match must not hide the online transport form.
        let dev = devices
            .iter()
            .find(|d| d.state == DeviceState::Device && d.serial == resolved_serial)
            .or_else(|| {
                devices
                    .iter()
                    .find(|d| d.state == DeviceState::Device && serial_matches(&d.serial, resolved_serial))
            })
            .or_else(|| devices.iter().find(|d| d.serial == resolved_serial))
            .or_else(|| devices.iter().find(|d| serial_matches(&d.serial, resolved_serial)));
        let Some(dev) = dev else {
            // An alias whose stored serial is transport-unstable (Wi-Fi host:port
            // or mDNS) can survive a re-pair IP/suffix change. Only then, and only
            // when exactly one online device exists (within the requested transport),
            // resolve to it — and say so on stderr instead of silently switching.
            if let Some(stored) = aliases.get(target)
                && transport_unstable_serial(stored)
            {
                let candidates: Vec<&DeviceInfo> = devices
                    .iter()
                    .filter(|d| d.state == DeviceState::Device)
                    .filter(|d| transport.is_none_or(|t| t.matches(d)))
                    .collect();
                if candidates.len() == 1 {
                    let serial = candidates[0].serial.clone();
                    eprintln!(
                        "warning: alias '{target}' ({stored}) matched no device; using the only online device {serial}"
                    );
                    return Ok(serial);
                }
            }
            return Err(TargetError::NotFound(target.to_owned()));
        };
        return match dev.state {
            DeviceState::Device => Ok(dev.serial.clone()),
            DeviceState::Offline => Err(TargetError::Offline(target.to_owned())),
            DeviceState::Unauthorized => Err(TargetError::Unauthorized(target.to_owned())),
            DeviceState::Other(_) => Err(TargetError::Offline(target.to_owned())),
        };
    }

    let online: Vec<String> = devices
        .iter()
        .filter(|d| d.state == DeviceState::Device)
        .map(|d| d.serial.clone())
        .collect();
    match online.len() {
        0 => Err(TargetError::NoDevice),
        1 => Ok(online.into_iter().next().unwrap()),
        _ => Err(TargetError::Ambiguous(online)),
    }
}

/// Like [`resolve_target`], but an explicit selector wins while otherwise only
/// devices of the requested host transport (`-d` / `-e`) are considered.
pub fn resolve_target_with_transport(
    devices: &[DeviceInfo],
    aliases: &BTreeMap<String, String>,
    explicit: Option<&str>,
    transport: crate::host::HostTransport,
) -> Result<String, TargetError> {
    if explicit.is_some() {
        return resolve_target_inner(devices, aliases, explicit, Some(transport));
    }
    let filtered: Vec<DeviceInfo> = devices
        .iter()
        .filter(|device| transport.matches(device))
        .cloned()
        .collect();
    resolve_target(&filtered, aliases, None)
}

/// Parse `host:devices-l` output lines into `DeviceInfo` entries.
pub fn parse_devices_l(output: &str) -> Vec<DeviceInfo> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let mut parts = line.split_whitespace();
            let serial = parts.next()?.to_owned();
            let state = DeviceState::parse(parts.next()?);
            let mut product = None;
            let mut model = None;
            let mut device = None;
            let mut transport_id = None;
            let mut has_usb = false;
            for kv in parts {
                if let Some((k, v)) = kv.split_once(':') {
                    match k {
                        "product" => product = Some(v.to_owned()),
                        "model" => model = Some(v.to_owned()),
                        "device" => device = Some(v.to_owned()),
                        "transport_id" => transport_id = Some(v.to_owned()),
                        "usb" => has_usb = true,
                        _ => {}
                    }
                }
            }
            let transport = if has_usb {
                "usb".to_owned()
            } else if serial.contains(':') || serial.contains("_adb-tls-connect._tcp") {
                "wifi".to_owned()
            } else {
                "unknown".to_owned()
            };
            Some(DeviceInfo {
                serial,
                state,
                product,
                model,
                device,
                transport,
                transport_id,
            })
        })
        .collect()
}

/// Unwrap an mDNS wireless-debugging serial to the hardware serial the same
/// phone reports over USB.
///
/// `adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp` -> `R58M12345AB`
///
/// Non-mDNS serials (USB, `host:port`) are returned unchanged.
fn canonical_serial(serial: &str) -> &str {
    let base = serial
        .split_once("._adb-tls")
        .map_or(serial, |(stem, _)| stem);
    let Some(rest) = base.strip_prefix("adb-") else {
        return base;
    };
    rest.rsplit_once('-').map_or(rest, |(hardware, _)| hardware)
}

/// `host:port` wireless serials re-pair on a new port, so compare by host alone.
fn wifi_host(serial: &str) -> Option<&str> {
    let (host, port) = serial.rsplit_once(':')?;
    if !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
        Some(host)
    } else {
        None
    }
}

/// Match a device serial against a requested serial across transport rewrites:
/// exact, USB-vs-mDNS of the same hardware, or same Wi-Fi host on a new port.
fn serial_matches(actual: &str, wanted: &str) -> bool {
    actual == wanted
        || canonical_serial(actual) == canonical_serial(wanted)
        || matches!((wifi_host(actual), wifi_host(wanted)), (Some(a), Some(w)) if a == w)
}

/// Whether a stored alias serial can legitimately change form when the phone
/// re-pairs (Wi-Fi `host:port` or mDNS). Hardware serials are stable and must
/// never be silently remapped to a different device.
fn transport_unstable_serial(serial: &str) -> bool {
    wifi_host(serial).is_some() || serial.starts_with("adb-") || serial.contains("._adb-tls")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn device(serial: &str, state: DeviceState) -> DeviceInfo {
        device_with_transport(serial, state, "usb")
    }

    fn device_with_transport(serial: &str, state: DeviceState, transport: &str) -> DeviceInfo {
        DeviceInfo {
            serial: serial.to_owned(),
            state,
            product: None,
            model: None,
            device: None,
            transport: transport.to_owned(),
            transport_id: None,
        }
    }

    fn aliases(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn mdns_serial_unwraps_to_hardware_serial() {
        assert_eq!(
            canonical_serial("adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp"),
            "R58M12345AB"
        );
        assert_eq!(canonical_serial("R58M12345AB"), "R58M12345AB");
        assert_eq!(canonical_serial("192.0.2.10:37959"), "192.0.2.10:37959");
    }

    #[test]
    fn serial_matches_across_transport_forms() {
        let usb = "R58M12345AB";
        let mdns = "adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp";
        let stem = "adb-R58M12345AB-xY9zQ1";
        assert!(serial_matches(usb, mdns));
        assert!(serial_matches(mdns, usb));
        assert!(serial_matches(usb, stem));
        assert!(serial_matches(mdns, stem));
        assert_eq!(canonical_serial(stem), usb);
        assert!(serial_matches("192.0.2.10:41234", "192.0.2.10:37959"));
        assert!(!serial_matches("R58M12345AB", "OTHERDEVICE"));
        assert!(!serial_matches("192.0.2.10:37959", "192.0.2.99:37959"));
    }

    #[test]
    fn alias_resolves_to_online_usb_device_when_mdns_form_is_listed() {
        let devices = vec![
            device("R58M12345AB", DeviceState::Device),
            device("adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp", DeviceState::Device),
        ];
        let map = aliases(&[("f22", "R58M12345AB")]);
        assert_eq!(resolve_target(&devices, &map, Some("f22")).unwrap(), "R58M12345AB");
        assert_eq!(
            resolve_target(&devices, &map, Some("adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp")).unwrap(),
            "adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp"
        );
    }

    #[test]
    fn wifi_alias_survives_port_change() {
        let devices = vec![device("192.0.2.10:41234", DeviceState::Device)];
        let map = aliases(&[("f22", "192.0.2.10:37959")]);
        assert_eq!(resolve_target(&devices, &map, Some("f22")).unwrap(), "192.0.2.10:41234");
    }

    #[test]
    fn stale_alias_falls_back_only_when_one_device_is_online() {
        // Wi-Fi serial that matches no listed transport form.
        let map = aliases(&[("f22", "192.0.2.10:37959")]);
        let single = vec![device("R58M12345AB", DeviceState::Device)];
        assert_eq!(resolve_target(&single, &map, Some("f22")).unwrap(), "R58M12345AB");

        let two = vec![
            device("R58M12345AB", DeviceState::Device),
            device("OTHERDEVICE", DeviceState::Device),
        ];
        assert_eq!(
            resolve_target(&two, &map, Some("f22")),
            Err(TargetError::NotFound("f22".to_owned()))
        );
    }

    #[test]
    fn mdns_alias_resolves_to_usb_device() {
        let devices = vec![device("R58M12345AB", DeviceState::Device)];
        let map = aliases(&[("f22", "adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp")]);
        assert_eq!(resolve_target(&devices, &map, Some("f22")).unwrap(), "R58M12345AB");
    }

    #[test]
    fn unknown_serial_still_errors_when_not_an_alias() {
        let devices = vec![device("R58M12345AB", DeviceState::Device)];
        assert_eq!(
            resolve_target(&devices, &BTreeMap::new(), Some("nope")),
            Err(TargetError::NotFound("nope".to_owned()))
        );
    }

    #[test]
    fn prefers_online_transport_form_over_offline_exact_serial() {
        let mdns = "adb-R58M12345AB-xY9zQ1._adb-tls-connect._tcp";
        let devices = vec![
            device("R58M12345AB", DeviceState::Offline),
            device(mdns, DeviceState::Device),
        ];
        assert_eq!(resolve_target(&devices, &BTreeMap::new(), Some("R58M12345AB")).unwrap(), mdns);
        let map = aliases(&[("f22", "R58M12345AB")]);
        assert_eq!(resolve_target(&devices, &map, Some("f22")).unwrap(), mdns);
    }

    #[test]
    fn stable_hardware_alias_does_not_guess_another_device() {
        let devices = vec![device("OTHERDEVICE", DeviceState::Device)];
        let map = aliases(&[("f22", "R58M12345AB")]);
        assert_eq!(
            resolve_target(&devices, &map, Some("f22")),
            Err(TargetError::NotFound("f22".to_owned()))
        );
    }

    #[test]
    fn alias_fallback_honors_transport_filter() {
        use crate::host::HostTransport;
        let devices = vec![device_with_transport("R58M12345AB", DeviceState::Device, "usb")];
        let map = aliases(&[("f22", "192.0.2.10:37959")]);
        assert_eq!(
            resolve_target_with_transport(&devices, &map, Some("f22"), HostTransport::Usb).unwrap(),
            "R58M12345AB"
        );
        assert_eq!(
            resolve_target_with_transport(&devices, &map, Some("f22"), HostTransport::Local),
            Err(TargetError::NotFound("f22".to_owned()))
        );
    }
}
