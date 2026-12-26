//! HID keyboard/mouse state tests for UHID and AOA input modes.

use minifb::Key;

use crate::hid::{
    HidKey, HidKeyboard, HidMouse, hid_key_for_minifb_key, mouse_buttons_mask, scale_relative_delta,
};
use crate::input::map_minifb_key;

#[test]
fn issue_9_keyboard_maps_minifb_keys_to_hid_usages_and_modifiers() {
    assert_eq!(hid_key_for_minifb_key(Key::A), Some(HidKey::Usage(0x04)));
    assert_eq!(hid_key_for_minifb_key(Key::Z), Some(HidKey::Usage(0x1D)));
    assert_eq!(hid_key_for_minifb_key(Key::Key0), Some(HidKey::Usage(0x1E)));
    assert_eq!(hid_key_for_minifb_key(Key::Key9), Some(HidKey::Usage(0x27)));
    assert_eq!(
        hid_key_for_minifb_key(Key::Space),
        Some(HidKey::Usage(0x2C))
    );
    assert_eq!(
        hid_key_for_minifb_key(Key::Enter),
        Some(HidKey::Usage(0x28))
    );
    assert_eq!(
        hid_key_for_minifb_key(Key::Escape),
        Some(HidKey::Usage(0x29))
    );
    assert_eq!(hid_key_for_minifb_key(Key::F1), Some(HidKey::Usage(0x3A)));
    assert_eq!(hid_key_for_minifb_key(Key::F12), Some(HidKey::Usage(0x45)));
    assert_eq!(hid_key_for_minifb_key(Key::Up), Some(HidKey::Usage(0x52)));
    assert_eq!(
        hid_key_for_minifb_key(Key::LeftShift),
        Some(HidKey::Modifier(0x02))
    );
    assert_eq!(
        hid_key_for_minifb_key(Key::RightCtrl),
        Some(HidKey::Modifier(0x10))
    );
    assert_eq!(hid_key_for_minifb_key(Key::Unknown), None);
}

#[test]
fn issue_9_hid_keyboard_tracks_held_keys_and_emits_reports_on_change() {
    let mut keyboard = HidKeyboard::new();
    assert_eq!(
        keyboard.update(&[Key::A], |_| true),
        Some([0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00])
    );
    assert_eq!(keyboard.update(&[Key::A], |_| true), None);
    assert_eq!(
        keyboard.update(&[Key::LeftShift, Key::B], |_| true),
        Some([0x02, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00, 0x00])
    );
    assert_eq!(
        keyboard.update(&[Key::O, Key::LeftAlt], |key| key != Key::O),
        Some([0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])
    );
    assert_eq!(
        keyboard.update(&[], |_| true),
        Some([0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])
    );
    assert_eq!(keyboard.update(&[], |_| true), None);
}

#[test]
fn issue_9_hid_mouse_computes_relative_motion_buttons_and_scroll() {
    assert_eq!(mouse_buttons_mask(true, false, false), 0x01);
    assert_eq!(mouse_buttons_mask(false, true, false), 0x02);
    assert_eq!(mouse_buttons_mask(false, false, true), 0x04);
    assert_eq!(mouse_buttons_mask(true, true, true), 0x07);

    assert_eq!(scale_relative_delta(0.0, 1.0), 0);
    assert_eq!(scale_relative_delta(5.0, 1.0), 5);
    assert_eq!(scale_relative_delta(500.0, 1.0), 127);
    assert_eq!(scale_relative_delta(-500.0, 1.0), -127);
    assert_eq!(scale_relative_delta(10.0, 2.0), 20);

    let mut mouse = HidMouse::new();
    assert_eq!(mouse.update((100.0, 100.0), 0, (1.0, 1.0)), None);
    assert_eq!(
        mouse.update((105.0, 96.0), 1, (1.0, 1.0)),
        Some([0x01, 0x05, 0xFC, 0x00, 0x00])
    );
    assert_eq!(mouse.update((105.0, 96.0), 1, (1.0, 1.0)), None);
    assert_eq!(
        mouse.update((105.0, 96.0), 0, (1.0, 1.0)),
        Some([0x00, 0x00, 0x00, 0x00, 0x00])
    );
    assert_eq!(mouse.scroll(0, 0), None);
    assert_eq!(mouse.scroll(2, -3), Some([0x00, 0x00, 0x00, 0xFD, 0x02]));
}

#[test]
fn issue_9_sdk_key_map_includes_function_and_navigation_keys() {
    assert_eq!(map_minifb_key(Key::F1), Some(131));
    assert_eq!(map_minifb_key(Key::F12), Some(142));
    assert_eq!(map_minifb_key(Key::Home), Some(122));
    assert_eq!(map_minifb_key(Key::End), Some(123));
    assert_eq!(map_minifb_key(Key::PageUp), Some(92));
    assert_eq!(map_minifb_key(Key::PageDown), Some(93));
    assert_eq!(map_minifb_key(Key::Insert), Some(124));
    assert_eq!(map_minifb_key(Key::CapsLock), Some(115));
}
