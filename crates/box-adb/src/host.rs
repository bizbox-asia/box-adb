//! Host services: device state queries and `wait-for-*` condition waiting.
//!
//! These mirror the adb client commands `get-state`, `get-serialno`,
//! `get-devpath` and `wait-for-<transport>-<state>`. Queries use the ADB
//! server host services directly; waiting subscribes to the device watcher so
//! it reacts to changes instead of polling a fresh device list.

use std::thread;
use std::time::Duration;

use crate::client::AdbClient;
use crate::device::{DeviceInfo, DeviceState};
use crate::error::AdbError;
use crate::transport::read_len_string;

const WATCH_RETRY: Duration = Duration::from_millis(250);
const WATCH_ATTEMPTS: usize = 3;

/// Transport selector used by host services (`-d`, `-e` and `wait-for-usb-*`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HostTransport {
    #[default]
    Any,
    Usb,
    Local,
}

impl HostTransport {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "any" => Some(Self::Any),
            "usb" => Some(Self::Usb),
            "local" => Some(Self::Local),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Usb => "usb",
            Self::Local => "local",
        }
    }

    /// Whether a device entry belongs to this transport.
    ///
    /// Emulators are the "local" transport; `host:devices-l` does not mark
    /// them with a `usb:` field, so their `emulator-*` serial identifies them.
    pub fn matches(self, device: &DeviceInfo) -> bool {
        match self {
            Self::Any => true,
            Self::Usb => device.transport == "usb",
            Self::Local => device.transport == "local" || device.serial.starts_with("emulator-"),
        }
    }
}

/// Device selector for host queries: a serial wins over a transport filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostSelector {
    pub serial: Option<String>,
    pub transport: HostTransport,
}

impl HostSelector {
    pub fn any() -> Self {
        Self::default()
    }

    pub fn serial(serial: impl Into<String>) -> Self {
        Self {
            serial: Some(serial.into()),
            transport: HostTransport::Any,
        }
    }

    fn prefix(&self) -> String {
        match (&self.serial, self.transport) {
            (Some(serial), _) => format!("host-serial:{serial}:"),
            (None, HostTransport::Usb) => "host-usb:".to_owned(),
            (None, HostTransport::Local) => "host-local:".to_owned(),
            (None, HostTransport::Any) => "host:".to_owned(),
        }
    }
}

/// State waited for by `wait-for-*`. `Disconnect` waits for absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitState {
    Device,
    Recovery,
    Sideload,
    Bootloader,
    Rescue,
    Disconnect,
}

impl WaitState {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "device" => Some(Self::Device),
            "recovery" => Some(Self::Recovery),
            "sideload" => Some(Self::Sideload),
            "bootloader" => Some(Self::Bootloader),
            "rescue" => Some(Self::Rescue),
            "disconnect" => Some(Self::Disconnect),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Recovery => "recovery",
            Self::Sideload => "sideload",
            Self::Bootloader => "bootloader",
            Self::Rescue => "rescue",
            Self::Disconnect => "disconnect",
        }
    }

    fn matches(self, state: &DeviceState) -> bool {
        match self {
            // A device is only usable once it is authorized, so offline and
            // unauthorized entries never satisfy `wait-for-device`.
            Self::Device => *state == DeviceState::Device,
            Self::Disconnect => false,
            other => state_name(state) == other.name(),
        }
    }
}

fn state_name(state: &DeviceState) -> &str {
    match state {
        DeviceState::Device => "device",
        DeviceState::Offline => "offline",
        DeviceState::Unauthorized => "unauthorized",
        DeviceState::Other(other) => other,
    }
}

/// What to wait for: a selector plus the target state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitOptions {
    pub selector: HostSelector,
    pub state: WaitState,
}

impl WaitOptions {
    fn matches(&self, device: &DeviceInfo) -> bool {
        self.selector
            .serial
            .as_ref()
            .is_none_or(|serial| &device.serial == serial)
            && self.selector.transport.matches(device)
    }

    pub fn satisfied(&self, devices: &[DeviceInfo]) -> bool {
        if self.state == WaitState::Disconnect {
            !devices.iter().any(|device| self.matches(device))
        } else {
            devices
                .iter()
                .any(|device| self.matches(device) && self.state.matches(&device.state))
        }
    }
}

impl AdbClient {
    fn host_query(&self, selector: &HostSelector, service: &str) -> Result<String, AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(&mut stream, &format!("{}{service}", selector.prefix()))?;
        read_len_string(&mut stream)
    }

    /// `host:get-state` (or the serial / transport variant).
    pub fn get_state(&self, selector: &HostSelector) -> Result<String, AdbError> {
        self.host_query(selector, "get-state")
    }

    /// `host:get-serialno`.
    pub fn get_serialno(&self, selector: &HostSelector) -> Result<String, AdbError> {
        self.host_query(selector, "get-serialno")
    }

    /// `host:get-devpath`.
    pub fn get_devpath(&self, selector: &HostSelector) -> Result<String, AdbError> {
        self.host_query(selector, "get-devpath")
    }

    /// Block until the selected device reaches the requested state.
    ///
    /// Uses `host:track-devices-l` (the same watcher as the resident daemon),
    /// so it does not poll the device list and reacts to each change.
    pub fn wait_for(&self, options: &WaitOptions) -> Result<(), AdbError> {
        let mut attempts = 0;
        loop {
            let (updates, handle) = match self.watch_devices() {
                Ok(watch) => {
                    attempts = 0;
                    watch
                }
                Err(error) => {
                    attempts += 1;
                    if attempts >= WATCH_ATTEMPTS {
                        return Err(error);
                    }
                    thread::sleep(WATCH_RETRY);
                    continue;
                }
            };
            let mut reached = false;
            while let Ok(devices) = updates.recv() {
                if options.satisfied(&devices) {
                    reached = true;
                    break;
                }
            }
            drop(handle);
            if reached {
                return Ok(());
            }
            // The watcher stopped (server restart): reconnect and keep waiting.
            thread::sleep(WATCH_RETRY);
        }
    }
}
