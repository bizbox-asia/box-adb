//! OTG mode: control an Android device over USB without ADB using the Android
//! Open Accessory (AOA) protocol to expose HID keyboard, mouse and gamepad
//! devices to the device.

use std::time::Duration;

use box_proto::HidDeviceKind;
use nusb::MaybeFuture;
use nusb::transfer::{ControlIn, ControlOut, ControlType, Recipient};

use crate::args::{InputMode, MirrorArgs};
use crate::hid::{HidKeyboard, HidMouse, mouse_buttons_mask};

pub(crate) const AOA_GET_PROTOCOL_VERSION: u8 = 51;
pub(crate) const AOA_SEND_STRING: u8 = 52;
pub(crate) const AOA_SET_ACCESSORY: u8 = 53;
pub(crate) const AOA_REGISTER_HID: u8 = 54;
pub(crate) const AOA_UNREGISTER_HID: u8 = 55;
pub(crate) const AOA_SET_HID_REPORT_DESC: u8 = 56;
pub(crate) const AOA_SEND_HID_EVENT: u8 = 57;

const AOA_VENDOR_ID: u16 = 0x18d1;
const AOA_ACCESSORY_PRODUCT_IDS: std::ops::RangeInclusive<u16> = 0x2d00..=0x2d05;

const AOA_CONTROL_TIMEOUT: Duration = Duration::from_secs(1);
const OTG_WINDOW_WIDTH: usize = 480;
const OTG_WINDOW_HEIGHT: usize = 160;

/// Low-level USB control endpoint used by the AOA protocol.
pub(crate) trait AoaTransport {
    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &mut [u8],
    ) -> Result<usize, String>;
    fn control_out(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<(), String>;
}

/// Accessory-assigned HID device id for a HID device kind.
pub(crate) fn aoa_accessory_id(kind: HidDeviceKind) -> u16 {
    match kind {
        HidDeviceKind::Keyboard => 1,
        HidDeviceKind::Mouse => 2,
        HidDeviceKind::Gamepad => 3,
    }
}

/// Query the AOA protocol version (`ACCESSORY_GET_PROTOCOL_VERSION`, 2 bytes little-endian).
/// HID support requires AOAv2 (protocol version >= 2).
pub(crate) fn query_protocol_version(transport: &mut impl AoaTransport) -> Result<u16, String> {
    let mut data = [0u8; 2];
    let read = transport.control_in(AOA_GET_PROTOCOL_VERSION, 0, 0, &mut data)?;
    if read < data.len() {
        return Err(format!(
            "AOA protocol version reply too short: {read} byte(s)"
        ));
    }
    let version = u16::from_le_bytes(data);
    if version < 2 {
        return Err(format!(
            "device supports AOA protocol version {version}, but HID input requires AOAv2 (version 2)"
        ));
    }
    Ok(version)
}

/// Send one accessory identification string (NUL-terminated, max 256 bytes).
pub(crate) fn send_string(
    transport: &mut impl AoaTransport,
    index: u16,
    value: &str,
) -> Result<(), String> {
    let mut data = value.as_bytes().to_vec();
    if data.len() > 255 {
        data.truncate(255);
    }
    data.push(0);
    transport.control_out(AOA_SEND_STRING, 0, index, &data)
}

/// Ask the device to switch into accessory mode (`ACCESSORY_SET_ACCESSORY`).
pub(crate) fn set_accessory_mode(transport: &mut impl AoaTransport) -> Result<(), String> {
    transport.control_out(AOA_SET_ACCESSORY, 0, 0, &[])
}

/// Register a HID device and upload its report descriptor.
pub(crate) fn register_hid(
    transport: &mut impl AoaTransport,
    kind: HidDeviceKind,
) -> Result<(), String> {
    let id = aoa_accessory_id(kind);
    let descriptor = kind.report_descriptor();
    transport.control_out(
        AOA_REGISTER_HID,
        id,
        u16::try_from(descriptor.len())
            .map_err(|_| format!("{} report descriptor too large", kind.as_str()))?,
        &[],
    )?;
    transport.control_out(AOA_SET_HID_REPORT_DESC, id, 0, descriptor)
}

/// Send one HID input report to a registered HID device.
pub(crate) fn send_hid_event(
    transport: &mut impl AoaTransport,
    kind: HidDeviceKind,
    report: &[u8],
) -> Result<(), String> {
    transport.control_out(AOA_SEND_HID_EVENT, aoa_accessory_id(kind), 0, report)
}

/// Unregister a HID device from the Android device.
pub(crate) fn unregister_hid(
    transport: &mut impl AoaTransport,
    kind: HidDeviceKind,
) -> Result<(), String> {
    transport.control_out(AOA_UNREGISTER_HID, aoa_accessory_id(kind), 0, &[])
}

/// AOA host session: tracks which HID devices are registered and destroys them on drop.
pub(crate) struct AoaHid<T: AoaTransport> {
    transport: T,
    registered: Vec<HidDeviceKind>,
}

impl<T: AoaTransport> AoaHid<T> {
    pub(crate) fn connect(mut transport: T) -> Result<Self, String> {
        let version = query_protocol_version(&mut transport)?;
        println!("AOA HID: device reports protocol version {version}");
        Ok(Self {
            transport,
            registered: Vec::new(),
        })
    }

    pub(crate) fn transport(&self) -> &T {
        &self.transport
    }

    pub(crate) fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    pub(crate) fn is_registered(&self, kind: HidDeviceKind) -> bool {
        self.registered.contains(&kind)
    }

    pub(crate) fn register(&mut self, kind: HidDeviceKind) -> Result<(), String> {
        if self.registered.contains(&kind) {
            return Ok(());
        }
        register_hid(&mut self.transport, kind)?;
        self.registered.push(kind);
        Ok(())
    }

    pub(crate) fn send_input(&mut self, kind: HidDeviceKind, report: &[u8]) -> Result<(), String> {
        if !self.registered.contains(&kind) {
            return Err(format!(
                "AOA HID device {} is not registered",
                kind.as_str()
            ));
        }
        send_hid_event(&mut self.transport, kind, report)
    }

    pub(crate) fn unregister_all(&mut self) {
        let kinds: Vec<HidDeviceKind> = self.registered.drain(..).rev().collect();
        for kind in kinds {
            let _ = unregister_hid(&mut self.transport, kind);
        }
    }
}

impl<T: AoaTransport> Drop for AoaHid<T> {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

/// One USB device candidate for OTG selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsbDeviceCandidate {
    pub(crate) bus_id: String,
    pub(crate) device_address: u8,
    pub(crate) vendor_id: u16,
    pub(crate) product_id: u16,
    pub(crate) serial: String,
    pub(crate) manufacturer: Option<String>,
    pub(crate) product: Option<String>,
}

/// Format candidates like `scrcpy`/`adb`, marking the selected serial with `-->`.
pub(crate) fn format_usb_devices(devices: &[UsbDeviceCandidate], selected: Option<&str>) -> String {
    devices
        .iter()
        .map(|device| {
            let marker = if selected == Some(device.serial.as_str()) {
                "-->"
            } else {
                "   "
            };
            format!(
                "{marker} {:<18} ({:04x}:{:04x})  {} {}",
                device.serial,
                device.vendor_id,
                device.product_id,
                device.manufacturer.as_deref().unwrap_or("?"),
                device.product.as_deref().unwrap_or("?")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Select the single USB device matching `serial` (or the only one when no serial is given).
pub(crate) fn select_usb_device<'a>(
    candidates: &'a [UsbDeviceCandidate],
    serial: Option<&str>,
) -> Result<&'a UsbDeviceCandidate, String> {
    if candidates.is_empty() {
        return Err("No USB device found".to_owned());
    }
    let matching: Vec<&UsbDeviceCandidate> = candidates
        .iter()
        .filter(|candidate| serial.is_none_or(|serial| candidate.serial == serial))
        .collect();
    match matching.as_slice() {
        [] => Err(format!(
            "Could not find USB device {}\n{}",
            serial.unwrap_or_default(),
            format_usb_devices(candidates, None)
        )),
        [single] => Ok(*single),
        multiple => Err(format!(
            "Multiple ({}) USB devices found{}:\n{}\nSelect a device via -s (--serial)",
            multiple.len(),
            serial
                .map(|value| format!(" with serial {value}"))
                .unwrap_or_default(),
            format_usb_devices(candidates, serial)
        )),
    }
}

fn is_accessory_id(vendor_id: u16, product_id: u16) -> bool {
    vendor_id == AOA_VENDOR_ID && AOA_ACCESSORY_PRODUCT_IDS.contains(&product_id)
}

fn device_serial(info: &nusb::DeviceInfo) -> Option<String> {
    if let Some(serial) = info.serial_number() {
        return Some(serial.to_owned());
    }
    info.get_serial_number_string()
        .wait()
        .ok()
        .flatten()
        .filter(|serial| !serial.is_empty())
}

fn list_usb_entries() -> Result<Vec<(nusb::DeviceInfo, UsbDeviceCandidate)>, String> {
    let infos = nusb::list_devices()
        .wait()
        .map_err(|error| format!("list USB devices: {error}"))?;
    let mut entries = Vec::new();
    for info in infos {
        let Some(serial) = device_serial(&info).filter(|serial| !serial.is_empty()) else {
            continue;
        };
        let candidate = UsbDeviceCandidate {
            bus_id: info.bus_id().to_owned(),
            device_address: info.device_address(),
            vendor_id: info.vendor_id(),
            product_id: info.product_id(),
            serial,
            manufacturer: info.manufacturer_string().map(str::to_owned),
            product: info.product_string().map(str::to_owned),
        };
        entries.push((info, candidate));
    }
    Ok(entries)
}

fn open_transport(info: &nusb::DeviceInfo, serial: &str) -> Result<NusbAoa, String> {
    let device = info
        .open()
        .wait()
        .map_err(|error| format!("open USB device {serial}: {error}"))?;
    #[cfg(not(target_os = "windows"))]
    if device.active_configuration().is_err() {
        device
            .set_configuration(1)
            .wait()
            .map_err(|error| format!("set USB configuration on {serial}: {error}"))?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(NusbAoa { device })
    }
    #[cfg(target_os = "windows")]
    {
        let interface = device
            .detach_and_claim_interface(0)
            .wait()
            .map_err(|error| format!("claim USB interface 0 on {serial}: {error}"))?;
        Ok(NusbAoa { interface })
    }
}

/// Find and open the USB device selected by `serial` (or the only one with a serial number).
fn open_nusb_aoa(serial: Option<&str>) -> Result<(NusbAoa, String), String> {
    let entries = list_usb_entries()?;
    let candidates: Vec<UsbDeviceCandidate> = entries.iter().map(|(_, c)| c.clone()).collect();
    let selected_serial = select_usb_device(&candidates, serial)?.serial.clone();
    let (info, _) = entries
        .iter()
        .find(|(_, candidate)| candidate.serial == selected_serial)
        .ok_or_else(|| "USB device disappeared during selection".to_owned())?;
    Ok((open_transport(info, &selected_serial)?, selected_serial))
}

/// Wait for the device to re-enumerate with an AOA accessory USB id.
fn wait_for_accessory_device(serial: &str) -> Result<NusbAoa, String> {
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        let Ok(entries) = list_usb_entries() else {
            continue;
        };
        if let Some((info, _)) = entries.iter().find(|(_, candidate)| {
            candidate.serial == serial && is_accessory_id(candidate.vendor_id, candidate.product_id)
        }) {
            return open_transport(info, serial);
        }
    }
    Err(format!(
        "timed out waiting for USB device {serial} to re-enumerate in AOA accessory mode"
    ))
}

#[cfg(not(target_os = "windows"))]
struct NusbAoa {
    device: nusb::Device,
}

#[cfg(target_os = "windows")]
struct NusbAoa {
    interface: nusb::Interface,
}

impl NusbAoa {
    fn usb_control_in(&self, data: ControlIn) -> Result<Vec<u8>, String> {
        #[cfg(not(target_os = "windows"))]
        {
            self.device
                .control_in(data, AOA_CONTROL_TIMEOUT)
                .wait()
                .map_err(|error| format!("USB control IN request {}: {error}", data.request))
        }
        #[cfg(target_os = "windows")]
        {
            self.interface
                .control_in(data, AOA_CONTROL_TIMEOUT)
                .wait()
                .map_err(|error| format!("USB control IN request {}: {error}", data.request))
        }
    }

    fn usb_control_out(&self, data: ControlOut<'_>) -> Result<(), String> {
        #[cfg(not(target_os = "windows"))]
        {
            self.device
                .control_out(data, AOA_CONTROL_TIMEOUT)
                .wait()
                .map_err(|error| format!("USB control OUT request {}: {error}", data.request))
        }
        #[cfg(target_os = "windows")]
        {
            self.interface
                .control_out(data, AOA_CONTROL_TIMEOUT)
                .wait()
                .map_err(|error| format!("USB control OUT request {}: {error}", data.request))
        }
    }
}

impl AoaTransport for NusbAoa {
    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &mut [u8],
    ) -> Result<usize, String> {
        let control = ControlIn {
            control_type: ControlType::Vendor,
            recipient: Recipient::Device,
            request,
            value,
            index,
            length: u16::try_from(data.len())
                .map_err(|_| "AOA control_in buffer too large".to_owned())?,
        };
        let response = self.usb_control_in(control)?;
        let len = response.len().min(data.len());
        data[..len].copy_from_slice(&response[..len]);
        Ok(len)
    }

    fn control_out(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<(), String> {
        self.usb_control_out(ControlOut {
            control_type: ControlType::Vendor,
            recipient: Recipient::Device,
            request,
            value,
            index,
            data,
        })
    }
}

fn otg_hid_devices(opts: &MirrorArgs) -> Vec<HidDeviceKind> {
    let mut devices = Vec::new();
    if opts.input.keyboard == InputMode::Aoa {
        devices.push(HidDeviceKind::Keyboard);
    }
    if opts.input.mouse == InputMode::Aoa {
        devices.push(HidDeviceKind::Mouse);
    }
    if opts.input.gamepad == InputMode::Aoa {
        devices.push(HidDeviceKind::Gamepad);
    }
    devices
}

fn register_devices<T: AoaTransport>(
    aoa: &mut AoaHid<T>,
    devices: &[HidDeviceKind],
) -> Result<(), String> {
    for &kind in devices {
        aoa.register(kind)?;
    }
    Ok(())
}

fn switch_to_accessory<T: AoaTransport>(aoa: &mut AoaHid<T>, serial: &str) -> Result<(), String> {
    let transport = aoa.transport_mut();
    // Only send version and serial: omitting manufacturer/model suppresses the
    // Android app-association dialog for HID-only accessories.
    send_string(transport, 3, "1.0")?;
    send_string(transport, 5, serial)?;
    set_accessory_mode(transport)
}

/// Run mirror in OTG mode: capture keyboard/mouse locally and forward HID reports over AOA.
pub(crate) fn run_otg(opts: &MirrorArgs) -> Result<(), String> {
    let serial = opts.serial.clone().or_else(|| {
        std::env::var("ANDROID_SERIAL")
            .ok()
            .filter(|s| !s.is_empty())
    });
    let (transport, selected_serial) = open_nusb_aoa(serial.as_deref())?;
    let mut aoa = AoaHid::connect(transport)?;

    let devices = otg_hid_devices(opts);
    if devices.is_empty() {
        return Err(
            "OTG mode has no enabled HID input (use --keyboard=aoa, --mouse=aoa or --gamepad=aoa)"
                .to_owned(),
        );
    }
    if let Err(error) = register_devices(&mut aoa, &devices) {
        switch_to_accessory(&mut aoa, &selected_serial).map_err(|switch_error| {
            format!(
                "register AOA HID device on {selected_serial}: {error}; switch to accessory mode: {switch_error}"
            )
        })?;
        drop(aoa);
        let transport = wait_for_accessory_device(&selected_serial)?;
        let mut reopened = AoaHid::connect(transport)?;
        register_devices(&mut reopened, &devices)
            .map_err(|error| format!("register AOA HID device after mode switch: {error}"))?;
        aoa = reopened;
    }

    let names: Vec<&str> = devices.iter().map(|kind| kind.as_str()).collect();
    eprintln!(
        "box-mirror: OTG HID ready on USB device {selected_serial} ({})",
        names.join(", ")
    );

    let mut window = crate::ui::create_otg_window(opts)?;
    let mut render_buf = vec![0x0020_2020u32; OTG_WINDOW_WIDTH * OTG_WINDOW_HEIGHT];
    let mut keyboard = HidKeyboard::new();
    let mut mouse = HidMouse::new();
    let keyboard_enabled = opts.input.keyboard == InputMode::Aoa;
    let mouse_enabled = opts.input.mouse == InputMode::Aoa;

    while window.is_open() {
        use minifb::{Key, KeyRepeat, MouseButton, MouseMode};

        let cmd_held = window.is_key_down(Key::LeftSuper) || window.is_key_down(Key::RightSuper);
        let alt_held = window.is_key_down(Key::LeftAlt) || window.is_key_down(Key::RightAlt);
        let close_requested = window
            .get_keys_pressed(KeyRepeat::No)
            .into_iter()
            .any(|key| crate::input::is_window_close_shortcut_os(alt_held, cmd_held, key));
        if close_requested {
            break;
        }

        if keyboard_enabled {
            let held = window.get_keys();
            if let Some(report) = keyboard.update(&held, |key| {
                !crate::input::is_window_close_shortcut_os(alt_held, cmd_held, key)
            }) {
                let _ = aoa.send_input(HidDeviceKind::Keyboard, &report);
            }
        }

        if mouse_enabled {
            let buttons = mouse_buttons_mask(
                window.get_mouse_down(MouseButton::Left),
                window.get_mouse_down(MouseButton::Right),
                window.get_mouse_down(MouseButton::Middle),
            );
            if let Some(pos) = window.get_mouse_pos(MouseMode::Clamp)
                && let Some(report) = mouse.update(pos, buttons, (1.0, 1.0))
            {
                let _ = aoa.send_input(HidDeviceKind::Mouse, &report);
            }
            if let Some((sx, sy)) = window.get_scroll_wheel() {
                let round_scroll = |v: f32| -> i32 {
                    if v.abs() <= 0.1 {
                        0
                    } else if v.abs() < 1.0 {
                        v.signum() as i32
                    } else {
                        v.round() as i32
                    }
                };
                if let Some(report) = mouse.scroll(round_scroll(sx), round_scroll(sy)) {
                    let _ = aoa.send_input(HidDeviceKind::Mouse, &report);
                }
            }
        }

        let _ = window.update_with_buffer(&render_buf, OTG_WINDOW_WIDTH, OTG_WINDOW_HEIGHT);
    }

    aoa.unregister_all();
    Ok(())
}
