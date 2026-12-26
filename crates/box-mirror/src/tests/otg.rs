//! OTG / AOA HID protocol tests.

use std::sync::{Arc, Mutex};

use box_proto::HidDeviceKind;

use crate::hid::HidKeyboard;
use crate::otg::{
    AOA_GET_PROTOCOL_VERSION, AOA_REGISTER_HID, AOA_SEND_HID_EVENT, AOA_SET_HID_REPORT_DESC,
    AOA_UNREGISTER_HID, AoaHid, AoaTransport, UsbDeviceCandidate, aoa_accessory_id,
    format_usb_devices, query_protocol_version, register_hid, select_usb_device, send_hid_event,
    unregister_hid,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    ControlIn {
        request: u8,
        value: u16,
        index: u16,
        length: u16,
    },
    ControlOut {
        request: u8,
        value: u16,
        index: u16,
        data: Vec<u8>,
    },
}

struct MockTransport {
    calls: Arc<Mutex<Vec<Call>>>,
    protocol_version: u16,
}

impl MockTransport {
    fn new(protocol_version: u16) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            protocol_version,
        }
    }
}

impl AoaTransport for MockTransport {
    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &mut [u8],
    ) -> Result<usize, String> {
        self.calls.lock().unwrap().push(Call::ControlIn {
            request,
            value,
            index,
            length: data.len() as u16,
        });
        if request != AOA_GET_PROTOCOL_VERSION {
            return Err(format!("unexpected control_in request {request}"));
        }
        let bytes = self.protocol_version.to_le_bytes();
        let len = bytes.len().min(data.len());
        data[..len].copy_from_slice(&bytes[..len]);
        Ok(len)
    }

    fn control_out(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<(), String> {
        self.calls.lock().unwrap().push(Call::ControlOut {
            request,
            value,
            index,
            data: data.to_vec(),
        });
        Ok(())
    }
}

#[test]
fn issue_9_aoa_protocol_version_is_read_little_endian_and_requires_aoav2() {
    let mut ok = MockTransport::new(0x0200);
    assert_eq!(query_protocol_version(&mut ok).unwrap(), 0x0200);
    assert_eq!(
        ok.calls.lock().unwrap().clone(),
        vec![Call::ControlIn {
            request: 51,
            value: 0,
            index: 0,
            length: 2,
        }]
    );
    assert_eq!(AOA_GET_PROTOCOL_VERSION, 51);

    let mut v1 = MockTransport::new(1);
    let error = query_protocol_version(&mut v1).unwrap_err();
    assert!(error.contains("AOAv2"), "{error}");
}

#[test]
fn issue_9_aoa_registers_sends_and_unregisters_hid_devices() {
    let mut transport = MockTransport::new(2);
    let keyboard = HidDeviceKind::Keyboard;
    assert_eq!(aoa_accessory_id(keyboard), 1);
    assert_eq!(aoa_accessory_id(HidDeviceKind::Mouse), 2);
    assert_eq!(aoa_accessory_id(HidDeviceKind::Gamepad), 3);

    register_hid(&mut transport, keyboard).unwrap();
    send_hid_event(&mut transport, keyboard, &[0x02, 0x00, 0x04, 0, 0, 0, 0, 0]).unwrap();
    unregister_hid(&mut transport, keyboard).unwrap();

    let descriptor = keyboard.report_descriptor().to_vec();
    assert_eq!(
        transport.calls.lock().unwrap().clone(),
        vec![
            Call::ControlOut {
                request: AOA_REGISTER_HID,
                value: 1,
                index: descriptor.len() as u16,
                data: Vec::new(),
            },
            Call::ControlOut {
                request: AOA_SET_HID_REPORT_DESC,
                value: 1,
                index: 0,
                data: descriptor,
            },
            Call::ControlOut {
                request: AOA_SEND_HID_EVENT,
                value: 1,
                index: 0,
                data: vec![0x02, 0x00, 0x04, 0, 0, 0, 0, 0],
            },
            Call::ControlOut {
                request: AOA_UNREGISTER_HID,
                value: 1,
                index: 0,
                data: Vec::new(),
            },
        ]
    );
}

#[test]
fn issue_9_aoa_hid_session_tracks_devices_and_auto_unregisters() {
    let transport = MockTransport::new(2);
    let calls = Arc::clone(&transport.calls);
    let mut aoa = AoaHid::connect(transport).unwrap();
    assert_eq!(
        aoa.transport().calls.lock().unwrap().clone(),
        vec![Call::ControlIn {
            request: AOA_GET_PROTOCOL_VERSION,
            value: 0,
            index: 0,
            length: 2,
        }]
    );

    aoa.register(HidDeviceKind::Keyboard).unwrap();
    // registering the same device twice is idempotent
    aoa.register(HidDeviceKind::Keyboard).unwrap();
    assert!(aoa.is_registered(HidDeviceKind::Keyboard));
    assert!(!aoa.is_registered(HidDeviceKind::Mouse));
    assert!(
        aoa.send_input(HidDeviceKind::Mouse, &[1, 2, 3, 4, 5])
            .is_err()
    );

    aoa.register(HidDeviceKind::Gamepad).unwrap();
    aoa.send_input(HidDeviceKind::Keyboard, &[0x02, 0x00, 0x04, 0, 0, 0, 0, 0])
        .unwrap();
    drop(aoa);

    let calls = calls.lock().unwrap();
    let out_requests: Vec<(u8, u16)> = calls
        .iter()
        .filter_map(|call| match call {
            Call::ControlOut { request, value, .. } => Some((*request, *value)),
            _ => None,
        })
        .collect();
    assert_eq!(
        out_requests,
        vec![
            (AOA_REGISTER_HID, 1),
            (AOA_SET_HID_REPORT_DESC, 1),
            (AOA_REGISTER_HID, 3),
            (AOA_SET_HID_REPORT_DESC, 3),
            (AOA_SEND_HID_EVENT, 1),
            (AOA_UNREGISTER_HID, 3),
            (AOA_UNREGISTER_HID, 1),
        ]
    );
}

#[test]
fn issue_9_aoa_keyboard_reports_flow_through_hid_session() {
    let transport = MockTransport::new(2);
    let calls = Arc::clone(&transport.calls);
    let mut aoa = AoaHid::connect(transport).unwrap();
    aoa.register(HidDeviceKind::Keyboard).unwrap();
    let mut keyboard = HidKeyboard::new();
    let report = keyboard.update(&[minifb::Key::A], |_| true).unwrap();
    aoa.send_input(HidDeviceKind::Keyboard, &report).unwrap();

    let calls = calls.lock().unwrap();
    assert_eq!(
        calls.last(),
        Some(&Call::ControlOut {
            request: AOA_SEND_HID_EVENT,
            value: 1,
            index: 0,
            data: vec![0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
        })
    );
}

fn candidate(serial: &str, vendor_id: u16, product_id: u16) -> UsbDeviceCandidate {
    UsbDeviceCandidate {
        bus_id: "1".to_owned(),
        device_address: 2,
        vendor_id,
        product_id,
        serial: serial.to_owned(),
        manufacturer: Some("Google".to_owned()),
        product: Some("Pixel".to_owned()),
    }
}

#[test]
fn issue_9_otg_usb_device_selection_by_serial() {
    let pixel = candidate("AAA", 0x18d1, 0x4ee7);
    let other = candidate("BBB", 0x18d1, 0x4ee1);
    assert!(
        select_usb_device(&[], None)
            .unwrap_err()
            .contains("No USB device")
    );
    assert_eq!(
        select_usb_device(std::slice::from_ref(&pixel), None)
            .unwrap()
            .serial,
        "AAA"
    );
    assert_eq!(
        select_usb_device(std::slice::from_ref(&other), None)
            .unwrap()
            .serial,
        "BBB"
    );

    let multiple = vec![pixel.clone(), other.clone()];
    let error = select_usb_device(&multiple, None).unwrap_err();
    assert!(error.contains("Multiple"), "{error}");
    assert!(error.contains("AAA") && error.contains("BBB"), "{error}");
    assert_eq!(
        select_usb_device(&multiple, Some("BBB")).unwrap().serial,
        "BBB"
    );
    let missing = select_usb_device(&multiple, Some("CCC")).unwrap_err();
    assert!(missing.contains("CCC"), "{missing}");
}

#[test]
fn issue_9_otg_usb_device_listing_marks_selection() {
    let devices = vec![
        candidate("AAA", 0x18d1, 0x4ee7),
        candidate("BBB", 0x18d1, 0x4ee1),
    ];
    let text = format_usb_devices(&devices, Some("BBB"));
    assert!(text.contains("AAA"), "{text}");
    assert!(text.contains("--> BBB"), "{text}");
    assert!(text.contains("    AAA"), "{text}");
}
