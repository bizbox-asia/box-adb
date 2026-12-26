//! Display list and video source tests for mirroring.

use box_proto::DisplayDescriptor;

use crate::device::format_display_list;

#[test]
fn display_list_matches_adb_scrcpy_layout() {
    let displays = vec![
        DisplayDescriptor {
            id: 0,
            width: 1080,
            height: 2340,
            dpi: 440,
            rotation: 0,
            kind: "internal".to_owned(),
            name: "Built-in Screen".to_owned(),
        },
        DisplayDescriptor {
            id: 2,
            width: 1280,
            height: 720,
            dpi: 160,
            rotation: 1,
            kind: "virtual".to_owned(),
            name: "box-adb".to_owned(),
        },
    ];
    assert_eq!(
        format_display_list(&displays),
        "List of displays:\n    --display-id=0    (1080x2340 440dpi, internal, \"Built-in Screen\")\n    --display-id=2    (1280x720 160dpi, virtual, \"box-adb\")"
    );
}

#[test]
fn display_list_handles_empty_and_unknown_fields() {
    assert_eq!(format_display_list(&[]), "List of displays:\n    (none)");
    let display = DisplayDescriptor {
        id: 3,
        width: 720,
        height: 720,
        dpi: 1,
        rotation: 0,
        kind: "unknown".to_owned(),
        name: String::new(),
    };
    assert_eq!(
        format_display_list(&[display]),
        "List of displays:\n    --display-id=3    (720x720)"
    );
}
