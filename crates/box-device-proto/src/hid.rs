//! Virtual HID devices (keyboard, mouse, gamepad) shared by the mirror host and the
//! on-device agent.
//!
//! The report descriptors and report layouts follow the HID specification and match
//! the devices scrcpy exposes through UHID/AOA:
//! - keyboard: 8-byte boot-compatible report (modifiers, reserved, 6 key usages)
//! - mouse: 5-byte report (5 buttons, X, Y, wheel, AC pan)
//! - gamepad: 15-byte report (2 sticks, 2 triggers, 16 buttons, hat switch)

use crate::ProtoError;

pub const HID_KEYBOARD_REPORT_LEN: usize = 8;
pub const HID_MOUSE_REPORT_LEN: usize = 5;
pub const HID_GAMEPAD_REPORT_LEN: usize = 15;

/// USB HID modifier bits (byte 0 of a keyboard report).
pub mod hid_modifier {
    pub const LEFT_CTRL: u8 = 1 << 0;
    pub const LEFT_SHIFT: u8 = 1 << 1;
    pub const LEFT_ALT: u8 = 1 << 2;
    pub const LEFT_GUI: u8 = 1 << 3;
    pub const RIGHT_CTRL: u8 = 1 << 4;
    pub const RIGHT_SHIFT: u8 = 1 << 5;
    pub const RIGHT_ALT: u8 = 1 << 6;
    pub const RIGHT_GUI: u8 = 1 << 7;
}

/// Keyboard report descriptor (with LED output report).
pub const HID_KEYBOARD_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
    0x05, 0x07, // Usage Page (Key Codes)
    0x19, 0xE0, // Usage Minimum (224)
    0x29, 0xE7, // Usage Maximum (231)
    0x15, 0x00, // Logical Minimum (0)
    0x25, 0x01, // Logical Maximum (1)
    0x75, 0x01, // Report Size (1)
    0x95, 0x08, // Report Count (8)
    0x81, 0x02, // Input (Data, Variable, Absolute): modifier byte
    0x75, 0x08, // Report Size (8)
    0x95, 0x01, // Report Count (1)
    0x81, 0x01, // Input (Constant): reserved byte
    0x05, 0x08, // Usage Page (LEDs)
    0x19, 0x01, // Usage Minimum (1)
    0x29, 0x05, // Usage Maximum (5)
    0x75, 0x01, // Report Size (1)
    0x95, 0x05, // Report Count (5)
    0x91, 0x02, // Output (Data, Variable, Absolute): LED report
    0x75, 0x03, // Report Size (3)
    0x95, 0x01, // Report Count (1)
    0x91, 0x01, // Output (Constant): LED report padding
    0x05, 0x07, // Usage Page (Key Codes)
    0x19, 0x00, // Usage Minimum (0)
    0x29, 0x65, // Usage Maximum (101)
    0x15, 0x00, // Logical Minimum (0)
    0x25, 0x65, // Logical Maximum (101)
    0x75, 0x08, // Report Size (8)
    0x95, 0x06, // Report Count (6)
    0x81, 0x00, // Input (Data, Array): key usages
    0xC0, // End Collection
];

/// Mouse report descriptor (5 buttons, relative X/Y/wheel, AC Pan).
pub const HID_MOUSE_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xA1, 0x01, // Collection (Application)
    0x09, 0x01, // Usage (Pointer)
    0xA1, 0x00, // Collection (Physical)
    0x05, 0x09, // Usage Page (Buttons)
    0x19, 0x01, // Usage Minimum (1)
    0x29, 0x05, // Usage Maximum (5)
    0x15, 0x00, // Logical Minimum (0)
    0x25, 0x01, // Logical Maximum (1)
    0x95, 0x05, // Report Count (5)
    0x75, 0x01, // Report Size (1)
    0x81, 0x02, // Input (Data, Variable, Absolute): 5 button bits
    0x95, 0x01, // Report Count (1)
    0x75, 0x03, // Report Size (3)
    0x81, 0x01, // Input (Constant): 3 bits padding
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x30, // Usage (X)
    0x09, 0x31, // Usage (Y)
    0x09, 0x38, // Usage (Wheel)
    0x15, 0x81, // Logical Minimum (-127)
    0x25, 0x7F, // Logical Maximum (127)
    0x75, 0x08, // Report Size (8)
    0x95, 0x03, // Report Count (3)
    0x81, 0x06, // Input (Data, Variable, Relative): X, Y, Wheel
    0x05, 0x0C, // Usage Page (Consumer Page)
    0x0A, 0x38, 0x02, // Usage (AC Pan)
    0x15, 0x81, // Logical Minimum (-127)
    0x25, 0x7F, // Logical Maximum (127)
    0x75, 0x08, // Report Size (8)
    0x95, 0x01, // Report Count (1)
    0x81, 0x06, // Input (Data, Variable, Relative): AC Pan
    0xC0, // End Collection
    0xC0, // End Collection
];

/// Gamepad report descriptor (4 16-bit axes, 2 16-bit triggers, 16 buttons, hat switch).
pub const HID_GAMEPAD_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x05, // Usage (Gamepad)
    0xA1, 0x01, // Collection (Application)
    0xA1, 0x00, // Collection (Physical)
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x30, // Usage (X) left stick x
    0x09, 0x31, // Usage (Y) left stick y
    0x09, 0x33, // Usage (Rx) right stick x
    0x09, 0x34, // Usage (Ry) right stick y
    0x15, 0x00, // Logical Minimum (0)
    0x27, 0xFF, 0xFF, 0x00, 0x00, // Logical Maximum (65535)
    0x75, 0x10, // Report Size (16)
    0x95, 0x04, // Report Count (4)
    0x81, 0x02, // Input (Data, Variable, Absolute): 4x2 bytes
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x32, // Usage (Z)
    0x09, 0x35, // Usage (Rz)
    0x15, 0x00, // Logical Minimum (0)
    0x26, 0xFF, 0x7F, // Logical Maximum (32767)
    0x75, 0x10, // Report Size (16)
    0x95, 0x02, // Report Count (2)
    0x81, 0x02, // Input (Data, Variable, Absolute): L2/R2 triggers
    0x05, 0x09, // Usage Page (Buttons)
    0x19, 0x01, // Usage Minimum (1)
    0x29, 0x10, // Usage Maximum (16)
    0x15, 0x00, // Logical Minimum (0)
    0x25, 0x01, // Logical Maximum (1)
    0x95, 0x10, // Report Count (16)
    0x75, 0x01, // Report Size (1)
    0x81, 0x02, // Input (Data, Variable, Absolute): 16 button bits
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x39, // Usage (Hat switch)
    0x15, 0x01, // Logical Minimum (1)
    0x25, 0x08, // Logical Maximum (8)
    0x75, 0x04, // Report Size (4)
    0x95, 0x01, // Report Count (1)
    0x81, 0x42, // Input (Data, Variable, Null State): hat switch
    0xC0, // End Collection
    0xC0, // End Collection
];

/// Kind of virtual HID device exposed to Android via UHID or AOA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HidDeviceKind {
    Keyboard,
    Mouse,
    Gamepad,
}

impl HidDeviceKind {
    pub const ALL: [Self; 3] = [Self::Keyboard, Self::Mouse, Self::Gamepad];

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "keyboard" => Ok(Self::Keyboard),
            "mouse" => Ok(Self::Mouse),
            "gamepad" => Ok(Self::Gamepad),
            other => Err(format!(
                "invalid HID device {other:?}: expected keyboard, mouse or gamepad"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keyboard => "keyboard",
            Self::Mouse => "mouse",
            Self::Gamepad => "gamepad",
        }
    }

    /// Stable wire code used by `ControlMsg::UhidCreate` / `UhidDestroy` / `UhidInput`.
    pub fn code(self) -> u8 {
        match self {
            Self::Keyboard => 0,
            Self::Mouse => 1,
            Self::Gamepad => 2,
        }
    }

    pub fn from_code(code: u8) -> Result<Self, ProtoError> {
        match code {
            0 => Ok(Self::Keyboard),
            1 => Ok(Self::Mouse),
            2 => Ok(Self::Gamepad),
            other => Err(ProtoError::UnknownTag(other)),
        }
    }

    /// Name reported to Android as the input device name.
    pub fn device_name(self) -> &'static str {
        match self {
            Self::Keyboard => "box-adb keyboard",
            Self::Mouse => "box-adb mouse",
            Self::Gamepad => "box-adb gamepad",
        }
    }

    /// USB product id used for the virtual device (vendor id is `0x1234`).
    pub fn product_id(self) -> u32 {
        match self {
            Self::Keyboard => 0x0001,
            Self::Mouse => 0x0002,
            Self::Gamepad => 0x0003,
        }
    }

    pub fn report_descriptor(self) -> &'static [u8] {
        match self {
            Self::Keyboard => HID_KEYBOARD_REPORT_DESCRIPTOR,
            Self::Mouse => HID_MOUSE_REPORT_DESCRIPTOR,
            Self::Gamepad => HID_GAMEPAD_REPORT_DESCRIPTOR,
        }
    }

    /// Size in bytes of a single input report for this device.
    pub fn report_size(self) -> usize {
        match self {
            Self::Keyboard => HID_KEYBOARD_REPORT_LEN,
            Self::Mouse => HID_MOUSE_REPORT_LEN,
            Self::Gamepad => HID_GAMEPAD_REPORT_LEN,
        }
    }
}

/// Build an 8-byte keyboard report.
///
/// More than 6 simultaneous keys reports the USB HID phantom state (`ErrorRollOver`),
/// as required by the boot keyboard protocol.
pub fn keyboard_report(modifiers: u8, keys: &[u8]) -> [u8; HID_KEYBOARD_REPORT_LEN] {
    let mut report = [0u8; HID_KEYBOARD_REPORT_LEN];
    report[0] = modifiers;
    let mut count = 0;
    for &key in keys {
        if key == 0 {
            continue;
        }
        if count >= 6 {
            report[2..8].fill(0x01);
            return report;
        }
        report[2 + count] = key;
        count += 1;
    }
    report
}

/// Build a 5-byte mouse report: buttons, relative X, relative Y, vertical wheel, horizontal pan.
pub fn mouse_report(
    buttons: u8,
    dx: i8,
    dy: i8,
    vscroll: i8,
    hscroll: i8,
) -> [u8; HID_MOUSE_REPORT_LEN] {
    [buttons, dx as u8, dy as u8, vscroll as u8, hscroll as u8]
}

/// Build a 15-byte gamepad report: 4 16-bit stick axes, 2 16-bit triggers, 16 buttons, hat switch.
pub fn gamepad_report(
    axes: [u16; 4],
    triggers: [u16; 2],
    buttons: u16,
    hat: u8,
) -> [u8; HID_GAMEPAD_REPORT_LEN] {
    let mut report = [0u8; HID_GAMEPAD_REPORT_LEN];
    for (index, axis) in axes.iter().enumerate() {
        report[index * 2..index * 2 + 2].copy_from_slice(&axis.to_le_bytes());
    }
    for (index, trigger) in triggers.iter().enumerate() {
        report[8 + index * 2..10 + index * 2].copy_from_slice(&trigger.to_le_bytes());
    }
    report[12..14].copy_from_slice(&buttons.to_le_bytes());
    report[14] = hat;
    report
}

/// Map an Android `KeyEvent` keycode (the values used by the mirror/SDK input path)
/// to a USB HID keyboard usage id.
pub fn hid_usage_for_android_keycode(keycode: i32) -> Option<u8> {
    Some(match keycode {
        7..=16 => (keycode - 7 + 0x1E) as u8,      // 0..9
        29..=54 => (keycode - 29 + 0x04) as u8,    // A..Z
        66 => 0x28,                                // Enter
        111 => 0x29,                               // Escape
        67 => 0x2A,                                // Backspace
        61 => 0x2B,                                // Tab
        62 => 0x2C,                                // Space
        69 => 0x2D,                                // Minus
        70 => 0x2E,                                // Equals
        71 => 0x2F,                                // Left Bracket
        72 => 0x30,                                // Right Bracket
        73 => 0x31,                                // Backslash
        74 => 0x33,                                // Semicolon
        75 => 0x34,                                // Apostrophe
        68 => 0x35,                                // Grave
        55 => 0x36,                                // Comma
        56 => 0x37,                                // Period
        76 => 0x38,                                // Slash
        115 => 0x39,                               // Caps Lock
        131..=142 => (keycode - 131 + 0x3A) as u8, // F1..F12
        124 => 0x49,                               // Insert
        122 => 0x4A,                               // Home
        92 => 0x4B,                                // Page Up
        112 => 0x4C,                               // Delete
        123 => 0x4D,                               // End
        93 => 0x4E,                                // Page Down
        22 => 0x4F,                                // DPad Right
        21 => 0x50,                                // DPad Left
        20 => 0x51,                                // DPad Down
        19 => 0x52,                                // DPad Up
        143 => 0x53,                               // Num Lock
        154 => 0x54,                               // Numpad /
        155 => 0x55,                               // Numpad *
        156 => 0x56,                               // Numpad -
        157 => 0x57,                               // Numpad +
        160 => 0x58,                               // Numpad Enter
        145..=153 => (keycode - 145 + 0x59) as u8, // Numpad 1..9
        144 => 0x62,                               // Numpad 0
        158 => 0x63,                               // Numpad .
        82 => 0x65,                                // Menu
        _ => return None,
    })
}
