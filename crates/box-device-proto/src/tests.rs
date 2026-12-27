//! Unit tests for the protocol crate.

#[test]
fn t14_09_snapshot_preserves_package_and_refresh() {
    let req = ControlMsg::GetUiSnapshot { refresh: true };
    assert_eq!(ControlMsg::decode_frame(&req.encode_frame().unwrap()).unwrap(), req);
    let mut bytes = vec![0, 3, b'a', b'.', b'b', 0, 0];
    let snapshot = decode_ui_snapshot(&bytes).unwrap();
    assert_eq!(snapshot.active_package.as_deref(), Some("a.b"));
    assert!(snapshot.nodes.is_empty());
    bytes[2] = 0xff;
    assert_eq!(decode_ui_snapshot(&bytes), Err(ProtoError::InvalidUtf8));
    assert_eq!(decode_ui_snapshot(&[0, 3, b'a']), Err(ProtoError::Truncated));
}

use super::*;

#[test]
fn t14_10_ui_delta_control_messages_roundtrip() {
    for msg in [
        ControlMsg::GetUiDelta { base_seq: 0 },
        ControlMsg::GetUiDelta { base_seq: u64::MAX },
        ControlMsg::UiDelta(vec![0xFF, 1, 2, 3]),
        ControlMsg::UiDelta(Vec::new()),
        ControlMsg::GetUiEvents { since: 0 },
        ControlMsg::GetUiEvents { since: u64::MAX },
        ControlMsg::UiEvents(vec![1, 2, 3]),
        ControlMsg::UiEvents(Vec::new()),
        ControlMsg::UiPerform {
            query: "text_contains=Chrome;clickable=true".to_owned(),
            action: 1,
            text: "hello".to_owned(),
        },
        ControlMsg::UiPerform {
            query: String::new(),
            action: u32::MAX,
            text: String::new(),
        },
        ControlMsg::UiPerformed {
            ok: true,
            node: "[{\"text\":\"Chrome\"}]".to_owned(),
        },
        ControlMsg::UiPerformed {
            ok: false,
            node: "[]".to_owned(),
        },
    ] {
        assert_eq!(
            ControlMsg::decode_frame(&msg.encode_frame().unwrap()).unwrap(),
            msg
        );
    }
}

#[test]
fn t14_11_ui_action_names_parse() {
    assert_eq!(parse_ui_action("click"), Some(UI_ACTION_CLICK));
    assert_eq!(parse_ui_action("long-click"), Some(UI_ACTION_LONG_CLICK));
    assert_eq!(parse_ui_action("set-text"), Some(UI_ACTION_SET_TEXT));
    assert_eq!(parse_ui_action("scroll_forward"), Some(UI_ACTION_SCROLL_FORWARD));
    assert_eq!(parse_ui_action(" nope "), None);
}

#[test]
fn t0_04_and_t2_01_roundtrip_control_messages() {
    let cases = vec![
        ControlMsg::Ping(42),
        ControlMsg::Pong(42),
        ControlMsg::SetDisplayPower(DisplayPowerMode::Off),
        ControlMsg::SetDisplayPower(DisplayPowerMode::On),
        ControlMsg::SetClipboard {
            text: "Mới bắt đầu dùng Creator Studio Bizbox!".to_owned(),
            paste: true,
        },
        ControlMsg::InjectTouch {
            action: TouchAction::Down,
            pointer_id: 1,
            x: 540,
            y: 1200,
        },
        ControlMsg::InjectKey { keycode: 4 },
        ControlMsg::GetUiTree,
        ControlMsg::Shutdown,
    ];

    for msg in cases {
        let encoded = msg.encode_frame().expect("encode must succeed");
        let decoded = ControlMsg::decode_frame(&encoded).expect("decode must succeed");
        assert_eq!(msg, decoded);
    }
}

#[test]
fn t2_02_rejects_malformed_and_oversized_frames() {
    assert_eq!(ControlMsg::decode_frame(b"BAD!12345"), Err(ProtoError::InvalidMagic));
    assert_eq!(ControlMsg::decode_frame(b"P5RM"), Err(ProtoError::Truncated));

    let mut oversized = Vec::from(MAGIC);
    oversized.extend_from_slice(&((MAX_FRAME_SIZE as u32) + 1).to_be_bytes());
    oversized.push(0x01);
    assert_eq!(
        ControlMsg::decode_frame(&oversized),
        Err(ProtoError::Oversized(MAX_FRAME_SIZE + 1))
    );
}

#[test]
fn t4_01_video_packet_roundtrip() {
    let cfg = VideoPacket {
        width: 1080,
        height: 2340,
        pts_us: 0,
        is_config: true,
        is_keyframe: false,
        payload: vec![0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x28],
    };
    let encoded = cfg.encode().unwrap();
    let decoded = VideoPacket::decode(&encoded).unwrap();
    assert_eq!(cfg, decoded);

    let idr = VideoPacket {
        width: 1080,
        height: 2340,
        pts_us: 33_333,
        is_config: false,
        is_keyframe: true,
        payload: vec![0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84],
    };
    assert_eq!(VideoPacket::decode(&idr.encode().unwrap()).unwrap(), idr);
}

#[test]
fn t5_01_scale_for_max_size_preserves_aspect_and_alignment() {
    let (pw, ph) = scale_for_max_size(1080, 2340, 1024);
    assert!(pw <= 1024 && ph <= 1024);
    assert_eq!(pw % 8, 0);
    assert_eq!(ph % 8, 0);

    let (fw, fh) = scale_for_max_size(1768, 2208, 1280);
    assert!(fw <= 1280 && fh <= 1280);
    assert_eq!(fw % 8, 0);
    assert_eq!(fh % 8, 0);
}

#[test]
fn t6_01_and_t7_01_scroll_keymeta_and_audio_roundtrip() {
    let scroll = ControlMsg::InjectScroll {
        x: 540,
        y: 1200,
        hscroll: 0,
        vscroll: -2,
    };
    assert_eq!(
        ControlMsg::decode_frame(&scroll.encode_frame().unwrap()).unwrap(),
        scroll
    );

    let key_meta = ControlMsg::InjectKeyMeta {
        keycode: 29,
        metastate: 0x1000,
    };
    assert_eq!(
        ControlMsg::decode_frame(&key_meta.encode_frame().unwrap()).unwrap(),
        key_meta
    );

    let clip = ControlMsg::DeviceClipboard {
        seq: 5,
        text: "Xin chào Fold 3".to_owned(),
    };
    assert_eq!(
        ControlMsg::decode_frame(&clip.encode_frame().unwrap()).unwrap(),
        clip
    );

    let audio = AudioPacket {
        sample_rate: 48_000,
        channels: 2,
        pts_us: 12_345,
        payload: vec![0xAA, 0xBB, 0xCC, 0xDD],
    };
    assert_eq!(AudioPacket::decode(&audio.encode().unwrap()).unwrap(), audio);
}

#[test]
fn t10_02_get_frame_audio_config_and_inject_mouse_roundtrip() {
    let cases = vec![
        ControlMsg::GetFrame {
            max_size: 1080,
            format: FrameFormat::Jpeg,
            quality: 85,
        },
        ControlMsg::FrameData {
            width: 720,
            height: 1560,
            format: FrameFormat::Jpeg,
            data: vec![0xFF, 0xD8, 0xFF, 0xE0],
        },
        ControlMsg::AudioConfig {
            direction: AudioDirection::Uplink,
            codec: AudioCodec::Opus,
            sample_rate: 48_000,
            channels: 2,
        },
        ControlMsg::InjectMouse {
            action: MouseAction::HoverMove,
            buttons: 0,
            x: 540,
            y: 1200,
        },
        ControlMsg::ExecShell {
            cmd: "getprop ro.product.model".to_owned(),
        },
        ControlMsg::ShellOutput {
            output: "Pixel 5".to_owned(),
        },
        ControlMsg::GetUiTreeBin,
        ControlMsg::GetClipboard,
        ControlMsg::UiTreeBin(vec![0, 1, 1, 0, 0, 0, 10, 0, 0, 0, 20, 0, 0, 0, 30, 0, 0, 0, 40, 0, 2, b'i', b'd', 0, 2, b'h', b'i', 0, 0]),
    ];
    for msg in cases {
        let enc = msg.encode_frame().unwrap();
        assert_eq!(ControlMsg::decode_frame(&enc).unwrap(), msg);
    }
    let nodes = decode_ui_bin(&[0, 1, 1, 0, 0, 0, 10, 0, 0, 0, 20, 0, 0, 0, 30, 0, 0, 0, 40, 0, 2, b'i', b'd', 0, 2, b'h', b'i', 0, 0]).unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].text, "hi");
    assert_eq!(nodes[0].bounds, [10, 20, 30, 40]);
}

#[test]
fn t13_11_scale_image_for_max_size_contract() {
    // Invalid source dimensions
    assert_eq!(scale_image_for_max_size(0, 1080, 720), Err(ProtoError::InvalidDimensions));
    assert_eq!(scale_image_for_max_size(1080, 0, 720), Err(ProtoError::InvalidDimensions));

    // Zero max_size preserves original dimensions (including odd)
    assert_eq!(scale_image_for_max_size(101, 103, 0), Ok((101, 103)));

    // Portrait, landscape, square, odd across limits 1, 15, 16, 720, and source-equal
    for (w, h) in [(1080u16, 2340u16), (2340, 1080), (1000, 1000), (101, 203)] {
        assert_eq!(scale_image_for_max_size(w, h, w.max(h)), Ok((w, h)));
        for lim in [1u16, 15, 16, 720] {
            let (ow, oh) = scale_image_for_max_size(w, h, lim).unwrap();
            assert!(ow >= 1 && oh >= 1);
            assert!(ow <= lim && oh <= lim, "({ow},{oh}) exceeded {lim}");
        }
    }
    assert_eq!(scale_image_for_max_size(1080, 2340, 720), Ok((332, 720)));
}

#[test]
fn t13_12_scale_video_for_max_size_alignment_and_rejects_impossible() {
    assert_eq!(scale_video_for_max_size(1080, 2340, 1), Err(ProtoError::InvalidDimensions));
    assert_eq!(scale_video_for_max_size(1080, 2340, 15), Err(ProtoError::InvalidDimensions));
    // Extreme aspect ratio where short edge < 16 after scaling
    assert_eq!(scale_video_for_max_size(1080, 2340, 20), Err(ProtoError::InvalidDimensions));

    // Portrait & landscape near alignment boundary
    let (pw, ph) = scale_video_for_max_size(1080, 2340, 720).unwrap();
    assert_eq!((pw % 8, ph % 8), (0, 0));
    assert!(pw >= 16 && ph >= 16 && pw <= 720 && ph <= 720);

    let (lw, lh) = scale_video_for_max_size(2340, 1080, 720).unwrap();
    assert_eq!((lw % 8, lh % 8), (0, 0));
    assert!(lw >= 16 && lh >= 16 && lw <= 720 && lh <= 720);
}

#[test]
fn mirror_video_config_parses_display_and_camera_options() {
    let default = MirrorVideoConfig::default();
    assert_eq!(default.encode(), "");
    assert_eq!(MirrorVideoConfig::parse("").unwrap(), default);

    let display = MirrorVideoConfig {
        display_id: Some(2),
        ..MirrorVideoConfig::default()
    };
    assert_eq!(display.encode(), "display_id=2");
    assert_eq!(MirrorVideoConfig::parse("display_id=2").unwrap(), display);

    for (raw, expected) in [
        (
            "1080x2340",
            NewDisplay {
                width: Some(1080),
                height: Some(2340),
                dpi: None,
            },
        ),
        (
            "1080x2340/420",
            NewDisplay {
                width: Some(1080),
                height: Some(2340),
                dpi: Some(420),
            },
        ),
        (
            "/240",
            NewDisplay {
                width: None,
                height: None,
                dpi: Some(240),
            },
        ),
        ("default", NewDisplay::default()),
    ] {
        assert_eq!(NewDisplay::parse(raw).unwrap(), expected, "{raw}");
        assert_eq!(
            NewDisplay::parse(&expected.encode()).unwrap(),
            expected,
            "{raw}"
        );
    }

    let new_display = MirrorVideoConfig {
        new_display: Some(NewDisplay::parse("1920x1080/240").unwrap()),
        ..MirrorVideoConfig::default()
    };
    assert_eq!(new_display.encode(), "new_display=1920x1080/240");
    assert_eq!(
        MirrorVideoConfig::parse(&new_display.encode()).unwrap(),
        new_display
    );

    let camera = MirrorVideoConfig {
        video_source: VideoSource::Camera,
        camera_facing: Some(CameraFacing::Back),
        camera_size: Some((1920, 1080)),
        ..MirrorVideoConfig::default()
    };
    assert_eq!(
        camera.encode(),
        "video_source=camera;camera_facing=back;camera_size=1920x1080"
    );
    assert_eq!(MirrorVideoConfig::parse(&camera.encode()).unwrap(), camera);
}

#[test]
fn mirror_video_config_rejects_invalid_values() {
    assert!(VideoSource::parse("screen").is_err());
    assert!(CameraFacing::parse("side").is_err());
    for bad in [
        "0x720",
        "1280x0",
        "1280",
        "abcxdef",
        "/0",
        "1280x720/",
        "1280x720/0",
    ] {
        assert!(NewDisplay::parse(bad).is_err(), "{bad}");
    }
    for bad in [
        "display_id=-1",
        "display_id=abc",
        "new_display=0x720",
        "video_source=screen",
        "camera_facing=side",
        "camera_size=bad",
        "unknown=1",
        "display_id=1;new_display=1280x720",
        "missing_equals",
    ] {
        assert!(MirrorVideoConfig::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(parse_video_size("1280x720").unwrap(), (1280, 720));
    assert_eq!(parse_video_size("1920X1080").unwrap(), (1920, 1080));
    assert!(parse_video_size("1280").is_err());
}

#[test]
fn display_list_control_message_roundtrips() {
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
    let request = ControlMsg::ListDisplays;
    assert_eq!(
        ControlMsg::decode_frame(&request.encode_frame().unwrap()).unwrap(),
        request
    );
    let reply = ControlMsg::DisplayList(displays);
    assert_eq!(
        ControlMsg::decode_frame(&reply.encode_frame().unwrap()).unwrap(),
        reply
    );
    let empty = ControlMsg::DisplayList(Vec::new());
    assert_eq!(
        ControlMsg::decode_frame(&empty.encode_frame().unwrap()).unwrap(),
        empty
    );
}

#[test]
fn high_fix_rejects_short_body_and_length_overflow_without_panic() {
    for tag in [0x0Au8, 0x0E, 0x13, 0x14, 0x16] {
        assert_eq!(
            ControlMsg::decode_frame(&[b'P', b'5', b'R', b'M', 0, 0, 0, 1, tag]),
            Err(ProtoError::Truncated)
        );
    }
    // SetClipboard with inner len = 0xFFFF_FFFC (must not overflow on 32-bit or panic)
    let frame = [b'P', b'5', b'R', b'M', 0, 0, 0, 6, 0x04, 0x00, 0xFF, 0xFF, 0xFF, 0xFC];
    assert_eq!(ControlMsg::decode_frame(&frame), Err(ProtoError::Oversized(0xFFFF_FFFC)));
}

#[test]
fn issue_9_hid_device_kinds_descriptors_and_reports() {
    assert_eq!(HidDeviceKind::parse("keyboard").unwrap(), HidDeviceKind::Keyboard);
    assert_eq!(HidDeviceKind::parse("mouse").unwrap(), HidDeviceKind::Mouse);
    assert_eq!(HidDeviceKind::parse("gamepad").unwrap(), HidDeviceKind::Gamepad);
    assert!(HidDeviceKind::parse("joystick").is_err());

    for kind in HidDeviceKind::ALL {
        assert_eq!(HidDeviceKind::from_code(kind.code()).unwrap(), kind);
        assert!(kind.report_descriptor().ends_with(&[0xC0]));
        assert!(!kind.device_name().is_empty());
        assert!(kind.product_id() != 0);
    }
    assert!(HidDeviceKind::from_code(99).is_err());

    assert_eq!(
        &HidDeviceKind::Keyboard.report_descriptor()[..4],
        &[0x05, 0x01, 0x09, 0x06]
    );
    assert_eq!(HidDeviceKind::Keyboard.report_size(), 8);
    assert_eq!(
        &HidDeviceKind::Mouse.report_descriptor()[..4],
        &[0x05, 0x01, 0x09, 0x02]
    );
    assert_eq!(HidDeviceKind::Mouse.report_size(), 5);
    assert_eq!(
        &HidDeviceKind::Gamepad.report_descriptor()[..4],
        &[0x05, 0x01, 0x09, 0x05]
    );
    assert_eq!(HidDeviceKind::Gamepad.report_size(), 15);

    assert_eq!(
        keyboard_report(0x02, &[0x04, 0x1A]),
        [0x02, 0x00, 0x04, 0x1A, 0x00, 0x00, 0x00, 0x00]
    );
    assert_eq!(
        keyboard_report(0x00, &[1, 2, 3, 4, 5, 6, 7]),
        [0x00, 0x00, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01]
    );
    assert_eq!(
        mouse_report(0x01, 5, -4, 1, -2),
        [0x01, 0x05, 0xFC, 0x01, 0xFE]
    );
    assert_eq!(
        gamepad_report(
            [0x1234, 0x0000, 0xFFFF, 0x8000],
            [0x7FFF, 0x0000],
            0x0041,
            8
        ),
        [
            0x34, 0x12, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x80, 0xFF, 0x7F, 0x00, 0x00, 0x41,
            0x00, 8
        ]
    );

    assert_eq!(hid_usage_for_android_keycode(29), Some(0x04)); // A
    assert_eq!(hid_usage_for_android_keycode(54), Some(0x1D)); // Z
    assert_eq!(hid_usage_for_android_keycode(7), Some(0x1E)); // 0
    assert_eq!(hid_usage_for_android_keycode(16), Some(0x27)); // 9
    assert_eq!(hid_usage_for_android_keycode(62), Some(0x2C)); // Space
    assert_eq!(hid_usage_for_android_keycode(66), Some(0x28)); // Enter
    assert_eq!(hid_usage_for_android_keycode(111), Some(0x29)); // Escape
    assert_eq!(hid_usage_for_android_keycode(19), Some(0x52)); // DPAD_UP
    assert_eq!(hid_usage_for_android_keycode(131), Some(0x3A)); // F1
    assert_eq!(hid_usage_for_android_keycode(999), None);
}

#[test]
fn issue_9_uhid_control_messages_roundtrip() {
    for msg in [
        ControlMsg::UhidCreate {
            kind: HidDeviceKind::Keyboard,
        },
        ControlMsg::UhidCreate {
            kind: HidDeviceKind::Mouse,
        },
        ControlMsg::UhidDestroy {
            kind: HidDeviceKind::Gamepad,
        },
        ControlMsg::UhidInput {
            kind: HidDeviceKind::Keyboard,
            report: vec![0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
        },
        ControlMsg::UhidInput {
            kind: HidDeviceKind::Mouse,
            report: Vec::new(),
        },
    ] {
        assert_eq!(
            ControlMsg::decode_frame(&msg.encode_frame().unwrap()).unwrap(),
            msg
        );
    }

    let mut frame = ControlMsg::UhidCreate {
        kind: HidDeviceKind::Keyboard,
    }
    .encode_frame()
    .unwrap();
    frame[9] = 99;
    assert_eq!(
        ControlMsg::decode_frame(&frame),
        Err(ProtoError::UnknownTag(99))
    );

    assert_eq!(
        ControlMsg::decode_frame(&[b'P', b'5', b'R', b'M', 0, 0, 0, 2, 0x23]),
        Err(ProtoError::Truncated)
    );
}

#[test]
fn issue_13_resolve_app_messages_roundtrip() {
    for msg in [
        ControlMsg::ResolveApp {
            name: "?firefox".to_owned(),
        },
        ControlMsg::AppResolved {
            package: "org.mozilla.firefox".to_owned(),
        },
    ] {
        let frame = msg.encode_frame().unwrap();
        assert_eq!(ControlMsg::decode_frame(&frame).unwrap(), msg);
    }
}

#[test]
fn issue_14_keep_active_roundtrip() {
    let msg = ControlMsg::KeepActive;
    let frame = msg.encode_frame().unwrap();
    assert_eq!(ControlMsg::decode_frame(&frame).unwrap(), msg);
}

#[test]
fn issue_15_inject_text_roundtrip() {
    let msg = ControlMsg::InjectText {
        text: "héllo wörld".to_owned(),
    };
    let frame = msg.encode_frame().unwrap();
    assert_eq!(ControlMsg::decode_frame(&frame).unwrap(), msg);
}
