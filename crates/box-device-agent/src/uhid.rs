//! Virtual HID devices for Android through `/dev/uhid` (UHID).
//!
//! The kernel ABI is `include/uapi/linux/uhid.h`. Short writes are extended with
//! zeroes by the kernel, so only the used prefix of `struct uhid_event` is written.

use std::collections::BTreeMap;
use std::io::Write;

use box_proto::HidDeviceKind;

/// `enum uhid_event_type` values from `include/uapi/linux/uhid.h`.
pub const UHID_DESTROY: u32 = 1;
pub const UHID_CREATE2: u32 = 11;
pub const UHID_INPUT2: u32 = 12;

/// `BUS_VIRTUAL` from `include/uapi/linux/input.h`.
pub const BUS_VIRTUAL: u16 = 0x06;
/// Vendor id reported for box-adb virtual devices.
pub const UHID_VENDOR_ID: u32 = 0x1234;
pub const UHID_VERSION: u32 = 1;
/// Maximum size of a HID input report (`UHID_DATA_MAX`).
pub const UHID_DATA_MAX: usize = 4096;

/// Build a `UHID_CREATE2` event for `kind`.
///
/// Layout: `type (u32) | name[128] | phys[64] | uniq[64] | rd_size (u16) |
/// bus (u16) | vendor (u32) | product (u32) | version (u32) | country (u32) |
/// rd_data[...]` (all little-endian).
pub fn create2_event(kind: HidDeviceKind) -> Vec<u8> {
    let descriptor = kind.report_descriptor();
    let mut event = vec![0u8; 280 + descriptor.len()];
    event[0..4].copy_from_slice(&UHID_CREATE2.to_le_bytes());
    let name = kind.device_name().as_bytes();
    let name_len = name.len().min(127);
    event[4..4 + name_len].copy_from_slice(&name[..name_len]);
    event[260..262].copy_from_slice(&(descriptor.len() as u16).to_le_bytes());
    event[262..264].copy_from_slice(&BUS_VIRTUAL.to_le_bytes());
    event[264..268].copy_from_slice(&UHID_VENDOR_ID.to_le_bytes());
    event[268..272].copy_from_slice(&kind.product_id().to_le_bytes());
    event[272..276].copy_from_slice(&UHID_VERSION.to_le_bytes());
    // country stays 0
    event[280..].copy_from_slice(descriptor);
    event
}

/// Build a `UHID_INPUT2` event carrying one HID input report.
///
/// Layout: `type (u32) | size (u16) | data[...]` (little-endian).
pub fn input2_event(report: &[u8]) -> Result<Vec<u8>, String> {
    if report.len() > UHID_DATA_MAX {
        return Err(format!(
            "UHID report too large: {} bytes (max {UHID_DATA_MAX})",
            report.len()
        ));
    }
    let mut event = Vec::with_capacity(6 + report.len());
    event.extend_from_slice(&UHID_INPUT2.to_le_bytes());
    event.extend_from_slice(&(report.len() as u16).to_le_bytes());
    event.extend_from_slice(report);
    Ok(event)
}

/// Build a `UHID_DESTROY` event.
pub fn destroy_event() -> [u8; 4] {
    UHID_DESTROY.to_le_bytes()
}

/// Sink for raw `/dev/uhid` event bytes.
pub trait UhidTransport {
    fn write_event(&mut self, event: &[u8]) -> Result<(), String>;
}

impl UhidTransport for std::fs::File {
    fn write_event(&mut self, event: &[u8]) -> Result<(), String> {
        self.write_all(event)
            .map_err(|error| format!("write /dev/uhid: {error}"))
    }
}

/// One UHID device per opened `HidDeviceKind`; dropping the set destroys leftover devices.
pub struct UhidDeviceSet<T: UhidTransport> {
    devices: BTreeMap<HidDeviceKind, T>,
}

impl<T: UhidTransport> Default for UhidDeviceSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: UhidTransport> UhidDeviceSet<T> {
    pub fn new() -> Self {
        Self {
            devices: BTreeMap::new(),
        }
    }

    pub fn is_open(&self, kind: HidDeviceKind) -> bool {
        self.devices.contains_key(&kind)
    }

    pub fn create(&mut self, kind: HidDeviceKind, mut transport: T) -> Result<(), String> {
        if self.devices.contains_key(&kind) {
            return Err(format!("UHID device {} is already open", kind.as_str()));
        }
        transport.write_event(&create2_event(kind))?;
        self.devices.insert(kind, transport);
        Ok(())
    }

    pub fn destroy(&mut self, kind: HidDeviceKind) -> Result<(), String> {
        let Some(mut transport) = self.devices.remove(&kind) else {
            return Ok(());
        };
        transport.write_event(&destroy_event())
    }

    pub fn input(&mut self, kind: HidDeviceKind, report: &[u8]) -> Result<(), String> {
        let event = input2_event(report)?;
        let transport = self
            .devices
            .get_mut(&kind)
            .ok_or_else(|| format!("UHID device {} is not open", kind.as_str()))?;
        transport.write_event(&event)
    }

    pub fn destroy_all(&mut self) {
        let kinds: Vec<HidDeviceKind> = self.devices.keys().copied().collect();
        for kind in kinds.into_iter().rev() {
            let _ = self.destroy(kind);
        }
    }
}

impl<T: UhidTransport> Drop for UhidDeviceSet<T> {
    fn drop(&mut self) {
        self.destroy_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use box_proto::HidDeviceKind;

    use super::*;

    #[derive(Clone)]
    struct RecordingTransport {
        events: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    impl RecordingTransport {
        fn new() -> (Self, Arc<Mutex<Vec<Vec<u8>>>>) {
            let events = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    events: Arc::clone(&events),
                },
                events,
            )
        }
    }

    impl UhidTransport for RecordingTransport {
        fn write_event(&mut self, event: &[u8]) -> Result<(), String> {
            self.events.lock().unwrap().push(event.to_vec());
            Ok(())
        }
    }

    #[test]
    fn create2_event_matches_uhid_kernel_abi() {
        let event = create2_event(HidDeviceKind::Keyboard);
        assert_eq!(
            u32::from_le_bytes(event[0..4].try_into().unwrap()),
            UHID_CREATE2
        );
        assert_eq!(
            &event[4..4 + b"box-adb keyboard".len()],
            b"box-adb keyboard"
        );
        assert_eq!(
            u16::from_le_bytes(event[260..262].try_into().unwrap()) as usize,
            HidDeviceKind::Keyboard.report_descriptor().len()
        );
        assert_eq!(
            u16::from_le_bytes(event[262..264].try_into().unwrap()),
            BUS_VIRTUAL
        );
        assert_eq!(
            u32::from_le_bytes(event[264..268].try_into().unwrap()),
            UHID_VENDOR_ID
        );
        assert_eq!(
            u32::from_le_bytes(event[268..272].try_into().unwrap()),
            HidDeviceKind::Keyboard.product_id()
        );
        assert_eq!(
            u32::from_le_bytes(event[272..276].try_into().unwrap()),
            UHID_VERSION
        );
        assert_eq!(u32::from_le_bytes(event[276..280].try_into().unwrap()), 0);
        assert_eq!(&event[280..], HidDeviceKind::Keyboard.report_descriptor());
        assert_eq!(
            event.len(),
            280 + HidDeviceKind::Keyboard.report_descriptor().len()
        );
    }

    #[test]
    fn input2_event_prefixes_type_and_length() {
        let event = input2_event(&[0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00]).unwrap();
        assert_eq!(
            u32::from_le_bytes(event[0..4].try_into().unwrap()),
            UHID_INPUT2
        );
        assert_eq!(u16::from_le_bytes(event[4..6].try_into().unwrap()), 8);
        assert_eq!(&event[6..], &[0x02, 0x00, 0x04, 0, 0, 0, 0, 0]);
        assert!(input2_event(&vec![0u8; UHID_DATA_MAX + 5]).is_err());
    }

    #[test]
    fn destroy_event_is_the_uhid_destroy_type() {
        assert_eq!(u32::from_le_bytes(destroy_event()), UHID_DESTROY);
    }

    #[test]
    fn device_set_writes_create_input_and_destroy_events() {
        let (transport, events) = RecordingTransport::new();
        let mut set = UhidDeviceSet::<RecordingTransport>::new();
        set.create(HidDeviceKind::Mouse, transport.clone()).unwrap();
        assert!(set.is_open(HidDeviceKind::Mouse));
        assert!(!set.is_open(HidDeviceKind::Keyboard));

        set.input(HidDeviceKind::Mouse, &[1, 2, 0, 0, 0]).unwrap();
        assert!(set.input(HidDeviceKind::Keyboard, &[0; 8]).is_err());
        assert!(set.create(HidDeviceKind::Mouse, transport).is_err());

        set.destroy(HidDeviceKind::Mouse).unwrap();
        assert!(!set.is_open(HidDeviceKind::Mouse));
        // destroying a closed device is a no-op
        set.destroy(HidDeviceKind::Mouse).unwrap();

        let events = events.lock().unwrap().clone();
        assert_eq!(events.len(), 3);
        assert_eq!(
            u32::from_le_bytes(events[0][0..4].try_into().unwrap()),
            UHID_CREATE2
        );
        assert_eq!(
            u32::from_le_bytes(events[1][0..4].try_into().unwrap()),
            UHID_INPUT2
        );
        assert_eq!(
            u32::from_le_bytes(events[2][0..4].try_into().unwrap()),
            UHID_DESTROY
        );
    }

    #[test]
    fn dropping_the_device_set_destroys_open_devices() {
        let (transport, events) = RecordingTransport::new();
        {
            let mut set = UhidDeviceSet::<RecordingTransport>::new();
            set.create(HidDeviceKind::Keyboard, transport.clone())
                .unwrap();
            set.create(HidDeviceKind::Gamepad, transport).unwrap();
        }
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(
            u32::from_le_bytes(events[0][0..4].try_into().unwrap()),
            UHID_CREATE2
        );
        assert_eq!(
            u32::from_le_bytes(events[1][0..4].try_into().unwrap()),
            UHID_CREATE2
        );
        assert_eq!(
            u32::from_le_bytes(events[2][0..4].try_into().unwrap()),
            UHID_DESTROY
        );
        assert_eq!(
            u32::from_le_bytes(events[3][0..4].try_into().unwrap()),
            UHID_DESTROY
        );
    }
}
