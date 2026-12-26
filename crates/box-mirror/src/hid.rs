//! Host-side HID input state for UHID (through the device agent) and OTG/AOA.

use std::collections::BTreeSet;

use box_proto::{keyboard_report, mouse_report};

/// One key that can appear in a HID keyboard report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HidKey {
    /// Keyboard usage id (USB HID usage page 0x07).
    Usage(u8),
    /// Modifier bit from box_proto::hid_modifier.
    Modifier(u8),
}

/// Map a minifb key to its HID usage id or modifier bit.
pub(crate) fn hid_key_for_minifb_key(key: minifb::Key) -> Option<HidKey> {
    use minifb::Key;
    let modifier = match key {
        Key::LeftCtrl => box_proto::hid_modifier::LEFT_CTRL,
        Key::LeftShift => box_proto::hid_modifier::LEFT_SHIFT,
        Key::LeftAlt => box_proto::hid_modifier::LEFT_ALT,
        Key::LeftSuper => box_proto::hid_modifier::LEFT_GUI,
        Key::RightCtrl => box_proto::hid_modifier::RIGHT_CTRL,
        Key::RightShift => box_proto::hid_modifier::RIGHT_SHIFT,
        Key::RightAlt => box_proto::hid_modifier::RIGHT_ALT,
        Key::RightSuper => box_proto::hid_modifier::RIGHT_GUI,
        _ => 0,
    };
    if modifier != 0 {
        return Some(HidKey::Modifier(modifier));
    }
    crate::input::map_minifb_key(key)
        .and_then(box_proto::hid_usage_for_android_keycode)
        .map(HidKey::Usage)
}

/// Track the currently held keys and emit an 8-byte HID keyboard report when the state changes.
#[derive(Default)]
pub(crate) struct HidKeyboard {
    usages: BTreeSet<u8>,
    modifiers: u8,
}

impl HidKeyboard {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Recompute the report from the currently held keys. Keys rejected by `accept`
    /// (mirror shortcuts) are left out. Returns `Some(report)` only when it changed.
    pub(crate) fn update(
        &mut self,
        keys: &[minifb::Key],
        mut accept: impl FnMut(minifb::Key) -> bool,
    ) -> Option<[u8; 8]> {
        let mut usages = BTreeSet::new();
        let mut modifiers = 0u8;
        for &key in keys {
            if !accept(key) {
                continue;
            }
            match hid_key_for_minifb_key(key) {
                Some(HidKey::Usage(usage)) => {
                    usages.insert(usage);
                }
                Some(HidKey::Modifier(bit)) => modifiers |= bit,
                None => {}
            }
        }
        if usages == self.usages && modifiers == self.modifiers {
            return None;
        }
        self.usages = usages;
        self.modifiers = modifiers;
        let keys: Vec<u8> = self.usages.iter().copied().collect();
        Some(keyboard_report(self.modifiers, &keys))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.usages.is_empty() && self.modifiers == 0
    }
}

/// Button bits for a HID mouse report (left, right, middle).
pub(crate) fn mouse_buttons_mask(left: bool, right: bool, middle: bool) -> u8 {
    u8::from(left) | (u8::from(right) << 1) | (u8::from(middle) << 2)
}

/// Scale a window-space delta to device pixels, clamping to the signed-byte HID range.
pub(crate) fn scale_relative_delta(delta: f32, factor: f32) -> i8 {
    (delta * factor).round().clamp(-127.0, 127.0) as i8
}

/// Track the pointer and emit 5-byte HID mouse reports (buttons, relative motion, wheel).
#[derive(Default)]
pub(crate) struct HidMouse {
    last_pos: Option<(f32, f32)>,
    buttons: u8,
}

impl HidMouse {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Feed the current absolute pointer position and button mask; returns a report
    /// when the buttons or the relative movement changed.
    pub(crate) fn update(
        &mut self,
        pos: (f32, f32),
        buttons: u8,
        scale: (f32, f32),
    ) -> Option<[u8; 5]> {
        let (dx, dy) = match self.last_pos {
            Some(prev) => (pos.0 - prev.0, pos.1 - prev.1),
            None => (0.0, 0.0),
        };
        self.last_pos = Some(pos);
        let dx = scale_relative_delta(dx, scale.0);
        let dy = scale_relative_delta(dy, scale.1);
        if dx == 0 && dy == 0 && buttons == self.buttons {
            return None;
        }
        self.buttons = buttons;
        Some(mouse_report(buttons, dx, dy, 0, 0))
    }

    /// Build a wheel/pan report without motion.
    pub(crate) fn scroll(&self, hscroll: i32, vscroll: i32) -> Option<[u8; 5]> {
        let hscroll = hscroll.clamp(-127, 127) as i8;
        let vscroll = vscroll.clamp(-127, 127) as i8;
        if hscroll == 0 && vscroll == 0 {
            return None;
        }
        Some(mouse_report(self.buttons, 0, 0, vscroll, hscroll))
    }

    pub(crate) fn reset_position(&mut self) {
        self.last_pos = None;
    }
}
