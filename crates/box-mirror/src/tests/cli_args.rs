//! CLI argument and shortcut tests.

use crate::args::{AudioSource, InputMode, parse_args_from};
use crate::input::{
    META_CTRL_ON, META_SHIFT_ON, compute_key_metastate, is_window_close_shortcut,
    map_minifb_key, match_shortcut, should_repeat_key,
};

#[test]
fn issue_scrcpy_unknown_flag_values_do_not_hijack_serial() {
    let with_bitrate = vec!["-b".to_owned(), "4M".to_owned()];
    assert_ne!(
        parse_args_from(&with_bitrate).unwrap().serial.as_deref(),
        Some("4M"),
        "-b 4M must not treat '4M' as device serial"
    );

    let with_fps = vec!["--max-fps".to_owned(), "30".to_owned()];
    assert_ne!(
        parse_args_from(&with_fps).unwrap().serial.as_deref(),
        Some("30"),
        "--max-fps 30 must not treat '30' as device serial"
    );

    let with_title = vec!["--window-title".to_owned(), "MyPhone".to_owned()];
    assert_ne!(
        parse_args_from(&with_title).unwrap().serial.as_deref(),
        Some("MyPhone"),
        "--window-title MyPhone must not treat 'MyPhone' as device serial"
    );
}

#[test]
fn issue_scrcpy_attached_short_flags_and_audio_playback_semantics() {
    let attached = vec!["-m1024".to_owned(), "-spixel5".to_owned()];
    let parsed = parse_args_from(&attached).unwrap();
    assert_eq!(parsed.max_size, 1024, "-m1024 should parse max_size=1024");
    assert_eq!(
        parsed.serial.as_deref(),
        Some("pixel5"),
        "-spixel5 should parse serial='pixel5'"
    );

    assert!(
        parse_args_from(&[]).unwrap().no_audio,
        "audio capture must be off by default"
    );

    let audio = vec!["--audio".to_owned()];
    assert!(
        !parse_args_from(&audio).unwrap().no_audio,
        "--audio should opt in to audio capture"
    );

    let no_audio_pb = vec!["--no-audio-playback".to_owned()];
    assert!(
        parse_args_from(&no_audio_pb).unwrap().no_audio,
        "--no-audio-playback should disable audio playback"
    );

    let no_playback = vec!["--no-playback".to_owned()];
    assert!(
        parse_args_from(&no_playback).unwrap().no_audio,
        "--no-playback must not be conflated with --audio"
    );

    let audio_then_no_audio = vec!["--audio".to_owned(), "--no-audio".to_owned()];
    assert!(
        parse_args_from(&audio_then_no_audio).unwrap().no_audio,
        "--no-audio should override an earlier --audio"
    );
}

#[test]
fn pkg2_parse_args_rejects_unknown_flags_missing_values_and_invalid_numbers() {
    assert!(
        parse_args_from(&["--unknown-flag".to_owned(), "bar".to_owned()]).is_err(),
        "unknown flags must return Err instead of letting values hijack serial"
    );
    assert!(
        parse_args_from(&["--serial".to_owned()]).is_err(),
        "missing value for --serial must return Err"
    );
    assert!(
        parse_args_from(&["--max-size".to_owned(), "abc".to_owned()]).is_err(),
        "non-numeric --max-size must return Err"
    );
    assert!(
        parse_args_from(&["-mabc".to_owned()]).is_err(),
        "non-numeric -mabc must return Err"
    );
    assert!(
        parse_args_from(&["--max-fps=xyz".to_owned()]).is_err(),
        "non-numeric --max-fps=xyz must return Err"
    );
}

#[test]
fn pkg2_parse_args_accepts_known_unsupported_scrcpy_equals_flags() {
    let args = vec![
        "--video-bit-rate=8M".to_owned(),
        "--tcpip=192.168.1.5".to_owned(),
        "--port=27183".to_owned(),
        "pixel5".to_owned(),
    ];
    let parsed = parse_args_from(&args).unwrap();
    assert_eq!(parsed.serial.as_deref(), Some("pixel5"));
}

#[test]
fn pkg2_modifier_metastate_combines_ctrl_and_shift_bits() {
    assert_eq!(compute_key_metastate(false, false), 0);
    assert_eq!(compute_key_metastate(false, true), META_SHIFT_ON);
    assert_eq!(compute_key_metastate(true, false), META_CTRL_ON);
    assert_eq!(compute_key_metastate(true, true), META_CTRL_ON | META_SHIFT_ON);
}

#[test]
fn pkg2_cmd_q_and_cmd_w_trigger_clean_window_exit() {
    use minifb::Key;
    assert!(is_window_close_shortcut(true, Key::Q));
    assert!(is_window_close_shortcut(true, Key::W));
    assert!(!is_window_close_shortcut(false, Key::Q));
    assert!(!is_window_close_shortcut(true, Key::C));
}

#[test]
fn pkg2_key_repeat_allowed_for_typing_but_not_shortcuts() {
    assert!(should_repeat_key(false, false, false));
    assert!(should_repeat_key(false, false, true)); // Shift+key typing repeats
    assert!(!should_repeat_key(true, false, false)); // Option shortcut does not repeat
    assert!(!should_repeat_key(false, true, false)); // Cmd/Ctrl shortcut does not repeat
}

#[test]
fn issue_scrcpy_escape_punctuation_and_delete_keycodes() {
    use minifb::Key;
    assert_eq!(
        map_minifb_key(Key::Escape),
        Some(111),
        "Escape should map to KEYCODE_ESCAPE (111) instead of closing window"
    );
    assert_eq!(map_minifb_key(Key::Period), Some(56));
    assert_eq!(map_minifb_key(Key::Comma), Some(55));
    assert_eq!(map_minifb_key(Key::Minus), Some(69));
    assert_eq!(map_minifb_key(Key::Equal), Some(70));
    assert_eq!(map_minifb_key(Key::Slash), Some(76));
    assert_eq!(map_minifb_key(Key::Delete), Some(112));
}

#[test]
fn issue_10_mirror_parses_display_discovery_and_target_options() {
    let list = parse_args_from(&["--list-displays".to_owned()]).unwrap();
    assert!(list.list_displays);

    let selected = parse_args_from(&["--display-id".to_owned(), "1".to_owned()]).unwrap();
    assert_eq!(selected.video.display_id, Some(1));
    assert!(!selected.list_displays);

    let eq = parse_args_from(&["--display-id=2".to_owned()]).unwrap();
    assert_eq!(eq.video.display_id, Some(2));

    let bare = parse_args_from(&["--new-display".to_owned()]).unwrap();
    assert_eq!(bare.video.new_display, Some(box_proto::NewDisplay::default()));
    assert_eq!(bare.video.display_id, None);

    let sized = parse_args_from(&["--new-display=1080x2400/420".to_owned()]).unwrap();
    assert_eq!(
        sized.video.new_display,
        Some(box_proto::NewDisplay {
            width: Some(1080),
            height: Some(2400),
            dpi: Some(420),
        })
    );

    let spaced = parse_args_from(&[
        "--new-display".to_owned(),
        "1280x720/240".to_owned(),
    ])
    .unwrap();
    assert_eq!(
        spaced.video.new_display,
        Some(box_proto::NewDisplay {
            width: Some(1280),
            height: Some(720),
            dpi: Some(240),
        })
    );

    let bare_with_serial = parse_args_from(&[
        "--new-display".to_owned(),
        "pixel5".to_owned(),
    ])
    .unwrap();
    assert_eq!(bare_with_serial.video.new_display, Some(box_proto::NewDisplay::default()));
    assert_eq!(bare_with_serial.serial.as_deref(), Some("pixel5"));
}

#[test]
fn issue_10_mirror_rejects_conflicting_or_invalid_display_options() {
    for args in [
        vec!["--new-display".to_owned(), "--display-id=1".to_owned()],
        vec!["--display-id=-1".to_owned()],
        vec!["--display-id=abc".to_owned()],
        vec!["--new-display=0x240".to_owned()],
        vec!["--new-display".to_owned(), "0x240".to_owned()],
        vec!["--new-display=1080x2400/0".to_owned()],
        vec!["--new-display=1080x2400/abc".to_owned()],
    ] {
        assert!(parse_args_from(&args).is_err(), "{args:?}");
    }
}

#[test]
fn issue_11_mirror_parses_camera_options() {
    let back = parse_args_from(&[
        "--video-source=camera".to_owned(),
        "--camera-facing".to_owned(),
        "back".to_owned(),
        "--camera-size=1920x1080".to_owned(),
    ])
    .unwrap();
    assert_eq!(back.video.video_source, box_proto::VideoSource::Camera);
    assert_eq!(back.video.camera_facing, Some(box_proto::CameraFacing::Back));
    assert_eq!(back.video.camera_size, Some((1920, 1080)));

    let front = parse_args_from(&[
        "--video-source".to_owned(),
        "camera".to_owned(),
        "--camera-facing=front".to_owned(),
        "--camera-size".to_owned(),
        "1280x720".to_owned(),
    ])
    .unwrap();
    assert_eq!(front.video.video_source, box_proto::VideoSource::Camera);
    assert_eq!(front.video.camera_facing, Some(box_proto::CameraFacing::Front));
    assert_eq!(front.video.camera_size, Some((1280, 720)));

    let display = parse_args_from(&["--video-source=display".to_owned()]).unwrap();
    assert_eq!(display.video.video_source, box_proto::VideoSource::Display);
}

#[test]
fn issue_11_mirror_rejects_invalid_camera_options() {
    for args in [
        vec!["--video-source=camera", "--camera-facing=side"],
        vec!["--video-source=camera", "--camera-size=0x720"],
        vec!["--video-source=screen"],
        vec!["--video-source=display", "--camera-facing=back"],
        vec!["--video-source=display", "--camera-size=1280x720"],
        vec!["--camera-facing=back"],
    ] {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        assert!(parse_args_from(&owned).is_err(), "{owned:?}");
    }
}

#[test]
fn issue_scrcpy_power_and_collapse_notifications_shortcuts() {
    assert!(
        match_shortcut(true, false, 'p').is_some(),
        "MOD+p should trigger Power key shortcut"
    );
    assert!(
        match_shortcut(true, true, 'n').is_some(),
        "MOD+Shift+n should collapse notifications"
    );
}

#[test]
fn issue_9_mirror_parses_otg_and_hid_input_modes() {
    let uhid = parse_args_from(&[
        "--keyboard=uhid".to_owned(),
        "--mouse".to_owned(),
        "uhid".to_owned(),
        "--gamepad".to_owned(),
    ])
    .unwrap();
    assert!(!uhid.otg);
    assert_eq!(uhid.input.keyboard, InputMode::Uhid);
    assert_eq!(uhid.input.mouse, InputMode::Uhid);
    assert_eq!(uhid.input.gamepad, InputMode::Uhid);
    assert_eq!(uhid.serial, None);

    let explicit = parse_args_from(&["--gamepad=uhid".to_owned()]).unwrap();
    assert_eq!(explicit.input.gamepad, InputMode::Uhid);

    let disabled = parse_args_from(&[
        "--keyboard=disabled".to_owned(),
        "--mouse=disabled".to_owned(),
    ])
    .unwrap();
    assert_eq!(disabled.input.keyboard, InputMode::Disabled);
    assert_eq!(disabled.input.mouse, InputMode::Disabled);

    let short = parse_args_from(&["-K".to_owned(), "-M".to_owned(), "-G".to_owned()]).unwrap();
    assert_eq!(short.input.keyboard, InputMode::Uhid);
    assert_eq!(short.input.mouse, InputMode::Uhid);
    assert_eq!(short.input.gamepad, InputMode::Uhid);

    // Defaults without OTG
    let defaults = parse_args_from(&[]).unwrap();
    assert_eq!(defaults.input.keyboard, InputMode::Sdk);
    assert_eq!(defaults.input.mouse, InputMode::Sdk);
    assert_eq!(defaults.input.gamepad, InputMode::Disabled);

    // OTG implies AOA keyboard/mouse and keeps gamepad disabled
    let otg = parse_args_from(&["--otg".to_owned()]).unwrap();
    assert!(otg.otg);
    assert_eq!(otg.input.keyboard, InputMode::Aoa);
    assert_eq!(otg.input.mouse, InputMode::Aoa);
    assert_eq!(otg.input.gamepad, InputMode::Disabled);

    // Bare --gamepad (or -G) in OTG enables the AOA gamepad
    for flag in ["--gamepad", "-G"] {
        let otg_gamepad =
            parse_args_from(&["--otg".to_owned(), flag.to_owned()]).unwrap();
        assert_eq!(otg_gamepad.input.gamepad, InputMode::Aoa, "{flag}");
    }

    let otg_custom = parse_args_from(&[
        "--otg".to_owned(),
        "--keyboard=disabled".to_owned(),
        "--mouse=aoa".to_owned(),
        "--gamepad=aoa".to_owned(),
        "R58M12345AB".to_owned(),
    ])
    .unwrap();
    assert_eq!(otg_custom.input.keyboard, InputMode::Disabled);
    assert_eq!(otg_custom.input.mouse, InputMode::Aoa);
    assert_eq!(otg_custom.input.gamepad, InputMode::Aoa);
    assert_eq!(otg_custom.serial.as_deref(), Some("R58M12345AB"));
}

#[test]
fn issue_9_mirror_rejects_invalid_or_conflicting_input_modes() {
    for args in [
        vec!["--keyboard=bogus"],
        vec!["--mouse=bogus"],
        vec!["--gamepad=bogus"],
        vec!["--keyboard"],
        vec!["--mouse"],
        vec!["--keyboard=uhid", "--otg"],
        vec!["--otg", "--mouse=sdk"],
        vec!["--otg", "--gamepad=uhid"],
        vec![
            "--otg",
            "--keyboard=disabled",
            "--mouse=disabled",
            "--gamepad=disabled",
        ],
        vec!["--keyboard=aoa"],
        vec!["--mouse=aoa"],
        vec!["--gamepad=aoa"],
        vec!["--otg", "--audio"],
        vec!["--otg", "--record", "out.h264"],
        vec!["--otg", "--list-displays"],
        vec!["--otg", "--new-display"],
        vec!["--otg", "--display-id=1"],
        vec!["--otg", "--video-source=camera"],
        vec!["--otg", "--screen-off"],
    ] {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        assert!(parse_args_from(&owned).is_err(), "{owned:?}");
    }
}

#[test]
fn issue_12_mirror_parses_audio_source_and_no_video() {
    use box_proto::AudioDirection;

    // Defaults: audio off, microphone source, video on.
    let defaults = parse_args_from(&[]).unwrap();
    assert!(defaults.no_audio);
    assert_eq!(defaults.audio_source, AudioSource::Mic);
    assert_eq!(defaults.audio_source.direction(), AudioDirection::Uplink);
    assert!(!defaults.no_video);

    // --audio-source=mic enables audio and keeps the mic capture path.
    for args in [
        vec!["--audio-source=mic"],
        vec!["--audio-source", "mic"],
    ] {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        let parsed = parse_args_from(&owned).unwrap();
        assert!(!parsed.no_audio, "{owned:?} should enable audio");
        assert_eq!(parsed.audio_source, AudioSource::Mic, "{owned:?}");
    }

    // A later --no-audio still wins, like --audio.
    let muted = parse_args_from(&[
        "--audio-source=mic".to_owned(),
        "--no-audio".to_owned(),
    ])
    .unwrap();
    assert!(muted.no_audio);

    // Audio-only mirror: no video stream, audio from the mic.
    let audio_only =
        parse_args_from(&["--no-video".to_owned(), "--audio".to_owned()]).unwrap();
    assert!(audio_only.no_video);
    assert!(!audio_only.no_audio);
    let audio_only_mic = parse_args_from(&[
        "--no-video".to_owned(),
        "--audio-source=mic".to_owned(),
    ])
    .unwrap();
    assert!(audio_only_mic.no_video);

    // OTG never has a video stream: --no-video is redundant but accepted.
    let otg = parse_args_from(&["--otg".to_owned(), "--no-video".to_owned()]).unwrap();
    assert!(otg.otg && otg.no_video);
}

#[test]
fn issue_12_mirror_rejects_unsupported_audio_sources_and_no_video_conflicts() {
    let invalid_source =
        parse_args_from(&["--audio-source=bogus".to_owned()]).unwrap_err();
    assert!(invalid_source.contains("--audio-source"), "{invalid_source}");

    // Playback capture needs MediaProjection, which the agent does not have.
    for unsupported in ["--audio-source=output", "--audio-source=playback"] {
        let error = parse_args_from(&[unsupported.to_owned()]).unwrap_err();
        assert!(error.contains("mic"), "{unsupported}: {error}");
    }

    for args in [
        vec!["--audio-source"],
        // Audio-only needs something to forward.
        vec!["--no-video"],
        // Video-only options cannot be combined with --no-video.
        vec!["--no-video", "--audio", "--record", "out.h264"],
        vec!["--no-video", "--audio", "--display-id=1"],
        vec!["--no-video", "--audio", "--new-display"],
        vec!["--no-video", "--audio", "--video-source=camera"],
        vec!["--no-video", "--audio", "--camera-facing=back"],
    ] {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        assert!(parse_args_from(&owned).is_err(), "{owned:?}");
    }

    let no_video_only = parse_args_from(&["--no-video".to_owned()]).unwrap_err();
    assert!(no_video_only.contains("--no-video"), "{no_video_only}");
}

#[test]
fn issue_13_mirror_parses_start_app_package_and_name() {
    use crate::args::StartApp;

    let plain = parse_args_from(&["--start-app=com.android.chrome".to_owned()]).unwrap();
    assert_eq!(
        plain.start_app,
        Some(StartApp {
            name: "com.android.chrome".to_owned(),
            force_stop: false,
            by_name: false,
        })
    );

    let spaced =
        parse_args_from(&["--start-app".to_owned(), "com.android.chrome".to_owned()]).unwrap();
    assert_eq!(
        spaced.start_app.as_ref().map(|app| app.name.as_str()),
        Some("com.android.chrome")
    );

    let force = parse_args_from(&["--start-app=+com.android.chrome".to_owned()]).unwrap();
    let spec = force.start_app.unwrap();
    assert!(spec.force_stop && !spec.by_name);
    assert_eq!(spec.name, "com.android.chrome");

    let by_name = parse_args_from(&["--start-app=?chrome".to_owned()]).unwrap();
    let spec = by_name.start_app.unwrap();
    assert!(spec.by_name && !spec.force_stop);
    assert_eq!(spec.name, "chrome");

    let both = parse_args_from(&["--start-app=+?chrome".to_owned()]).unwrap();
    let spec = both.start_app.unwrap();
    assert!(spec.by_name && spec.force_stop);
    assert_eq!(spec.name, "chrome");

    assert_eq!(parse_args_from(&[]).unwrap().start_app, None);
}

#[test]
fn issue_13_mirror_rejects_invalid_start_app() {
    for args in [
        vec!["--start-app"],
        vec!["--start-app="],
        vec!["--start-app=+"],
        vec!["--start-app=?"],
        vec!["--start-app=+?"],
        vec!["--otg", "--start-app=com.android.chrome"],
    ] {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        assert!(parse_args_from(&owned).is_err(), "{owned:?}");
    }
}

#[test]
fn issue_14_mirror_parses_lifecycle_options() {
    use crate::args::PauseOnExit;

    let defaults = parse_args_from(&[]).unwrap();
    assert_eq!(defaults.pause_on_exit, PauseOnExit::False);
    assert!(!defaults.power_off_on_close);
    assert!(!defaults.no_cleanup);
    assert!(!defaults.keep_active);

    let bare = parse_args_from(&["--pause-on-exit".to_owned()]).unwrap();
    assert_eq!(bare.pause_on_exit, PauseOnExit::True);

    for (raw, expected) in [
        ("true", PauseOnExit::True),
        ("false", PauseOnExit::False),
        ("if-error", PauseOnExit::IfError),
    ] {
        let parsed = parse_args_from(&[format!("--pause-on-exit={raw}")]).unwrap();
        assert_eq!(parsed.pause_on_exit, expected, "{raw}");
    }
    let spaced =
        parse_args_from(&["--pause-on-exit".to_owned(), "if-error".to_owned()]).unwrap();
    assert_eq!(spaced.pause_on_exit, PauseOnExit::IfError);

    let all = parse_args_from(&[
        "--power-off-on-close".to_owned(),
        "--no-cleanup".to_owned(),
        "--keep-active".to_owned(),
    ])
    .unwrap();
    assert!(all.power_off_on_close);
    assert!(all.no_cleanup);
    assert!(all.keep_active);
}

#[test]
fn issue_14_pause_on_exit_modes_decide_when_to_pause() {
    use crate::args::{PauseOnExit, requested_pause_on_exit};

    assert!(!PauseOnExit::False.should_pause(true));
    assert!(PauseOnExit::True.should_pause(false));
    assert!(PauseOnExit::True.should_pause(true));
    assert!(!PauseOnExit::IfError.should_pause(false));
    assert!(PauseOnExit::IfError.should_pause(true));

    // The binary peeks at the raw arguments so it can pause even after a parse error.
    let args = |raw: &[&str]| raw.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
    assert_eq!(requested_pause_on_exit(&args(&[])), PauseOnExit::False);
    assert_eq!(
        requested_pause_on_exit(&args(&["--pause-on-exit"])),
        PauseOnExit::True
    );
    assert_eq!(
        requested_pause_on_exit(&args(&["--pause-on-exit=if-error"])),
        PauseOnExit::IfError
    );
    assert_eq!(
        requested_pause_on_exit(&args(&["--pause-on-exit", "false"])),
        PauseOnExit::False
    );
}

#[test]
fn issue_14_exit_display_power_follows_lifecycle_options() {
    use box_proto::DisplayPowerMode;

    let base = parse_args_from(&[]).unwrap();
    assert_eq!(crate::gui::exit_display_power(&base, false), None);
    assert_eq!(
        crate::gui::exit_display_power(&base, true),
        Some(DisplayPowerMode::On)
    );

    let no_cleanup = parse_args_from(&["--no-cleanup".to_owned()]).unwrap();
    assert_eq!(crate::gui::exit_display_power(&no_cleanup, true), None);

    let power_off = parse_args_from(&["--power-off-on-close".to_owned()]).unwrap();
    assert_eq!(
        crate::gui::exit_display_power(&power_off, false),
        Some(DisplayPowerMode::Off)
    );
    assert_eq!(
        crate::gui::exit_display_power(&power_off, true),
        Some(DisplayPowerMode::Off)
    );

    let both = parse_args_from(&[
        "--no-cleanup".to_owned(),
        "--power-off-on-close".to_owned(),
    ])
    .unwrap();
    assert_eq!(
        crate::gui::exit_display_power(&both, true),
        Some(DisplayPowerMode::Off)
    );
}

#[test]
fn issue_14_mirror_rejects_lifecycle_conflicts() {
    for args in [
        vec!["--pause-on-exit=bogus"],
        vec!["--otg", "--keep-active"],
        vec!["--otg", "--power-off-on-close"],
    ] {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        assert!(parse_args_from(&owned).is_err(), "{owned:?}");
    }

    // --pause-on-exit and --no-cleanup are meaningful with OTG too.
    let otg = parse_args_from(&[
        "--otg".to_owned(),
        "--pause-on-exit".to_owned(),
        "--no-cleanup".to_owned(),
    ])
    .unwrap();
    assert!(otg.otg && otg.no_cleanup);
    assert_eq!(otg.pause_on_exit, crate::args::PauseOnExit::True);
}

#[test]
fn issue_15_mirror_parses_clipboard_options() {
    let defaults = parse_args_from(&[]).unwrap();
    assert!(defaults.clipboard_autosync);
    assert!(!defaults.legacy_paste);

    let no_autosync = parse_args_from(&["--no-clipboard-autosync".to_owned()]).unwrap();
    assert!(!no_autosync.clipboard_autosync);
    // The last flag wins, like --audio / --no-audio.
    let reenabled = parse_args_from(&[
        "--no-clipboard-autosync".to_owned(),
        "--clipboard-autosync".to_owned(),
    ])
    .unwrap();
    assert!(reenabled.clipboard_autosync);
    let disabled = parse_args_from(&[
        "--clipboard-autosync".to_owned(),
        "--no-clipboard-autosync".to_owned(),
    ])
    .unwrap();
    assert!(!disabled.clipboard_autosync);

    let legacy = parse_args_from(&["--legacy-paste".to_owned()]).unwrap();
    assert!(legacy.legacy_paste);
}

#[test]
fn issue_15_paste_action_prefers_legacy_then_autosync() {
    use crate::event::PasteAction;

    let parse = |raw: &[&str]| {
        parse_args_from(&raw.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()).unwrap()
    };
    assert_eq!(crate::event::paste_action(&parse(&[])), PasteAction::SetClipboard);
    assert_eq!(
        crate::event::paste_action(&parse(&["--no-clipboard-autosync"])),
        PasteAction::InjectPaste
    );
    assert_eq!(
        crate::event::paste_action(&parse(&["--legacy-paste"])),
        PasteAction::TypeText
    );
    assert_eq!(
        crate::event::paste_action(&parse(&["--legacy-paste", "--no-clipboard-autosync"])),
        PasteAction::TypeText
    );
    assert_eq!(
        crate::event::paste_action(&parse(&[
            "--no-clipboard-autosync",
            "--clipboard-autosync"
        ])),
        PasteAction::SetClipboard
    );
}

#[test]
fn issue_15_device_clipboard_sync_skips_echoes_and_empty_text() {
    use crate::clipboard::{ClipboardLoopGuard, should_sync_device_clipboard};

    let mut guard = ClipboardLoopGuard::default();
    assert!(should_sync_device_clipboard(&mut guard, "hello"));
    assert!(!should_sync_device_clipboard(&mut guard, "hello"));
    assert!(should_sync_device_clipboard(&mut guard, "world"));
    assert!(!should_sync_device_clipboard(&mut guard, ""));

    // Text we pushed to the device must not come back to the host clipboard.
    guard.note("pushed");
    assert!(!should_sync_device_clipboard(&mut guard, "pushed"));
}

#[test]
fn issue_16_mirror_parses_print_fps() {
    assert!(!parse_args_from(&[]).unwrap().print_fps);
    assert!(parse_args_from(&["--print-fps".to_owned()]).unwrap().print_fps);
}

#[test]
fn issue_16_measured_fps_needs_a_full_second_window() {
    use std::time::Duration;

    use crate::gui::measured_fps;

    assert_eq!(measured_fps(10, Duration::from_millis(500)), None);
    assert_eq!(measured_fps(30, Duration::from_secs(1)), Some(30));
    assert_eq!(measured_fps(45, Duration::from_millis(1500)), Some(30));
    // Frames are counted from a generation delta; rounding is to the nearest integer.
    assert_eq!(measured_fps(29, Duration::from_secs(1)), Some(29));
    assert_eq!(measured_fps(0, Duration::from_secs(2)), Some(0));
}

#[test]
fn issue_17_mirror_parses_no_window() {
    assert!(!parse_args_from(&[]).unwrap().no_window);

    let headless = parse_args_from(&["--no-window".to_owned()]).unwrap();
    assert!(headless.no_window);

    // Recording and audio-only sessions can run headless.
    let recording = parse_args_from(&[
        "--no-window".to_owned(),
        "-r".to_owned(),
        "out.h264".to_owned(),
    ])
    .unwrap();
    assert!(recording.no_window);
    let audio = parse_args_from(&[
        "--no-window".to_owned(),
        "--no-video".to_owned(),
        "--audio".to_owned(),
    ])
    .unwrap();
    assert!(audio.no_window && audio.no_video && !audio.no_audio);
}

#[test]
fn issue_17_mirror_rejects_no_window_with_otg() {
    let owned = vec!["--otg".to_owned(), "--no-window".to_owned()];
    assert!(parse_args_from(&owned).is_err(), "{owned:?}");
}

#[test]
fn issue_18_mirror_parses_v4l2_sink() {
    let owned = vec!["--v4l2-sink".to_owned(), "/dev/video10".to_owned()];
    #[cfg(target_os = "linux")]
    {
        let parsed = parse_args_from(&owned).unwrap();
        assert_eq!(parsed.v4l2_sink.as_deref(), Some("/dev/video10"));
        let attached = parse_args_from(&["--v4l2-sink=/dev/video11".to_owned()]).unwrap();
        assert_eq!(attached.v4l2_sink.as_deref(), Some("/dev/video11"));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let error = parse_args_from(&owned).unwrap_err();
        assert!(error.contains("Linux"), "{error}");
    }
}

#[test]
fn issue_18_mirror_rejects_v4l2_sink_without_video_or_with_otg() {
    for args in [
        vec!["--v4l2-sink=/dev/video10", "--no-video", "--audio"],
        vec!["--v4l2-sink=/dev/video10", "--otg"],
    ] {
        let owned: Vec<String> = args.into_iter().map(str::to_owned).collect();
        assert!(parse_args_from(&owned).is_err(), "{owned:?}");
    }
}

#[test]
fn issue_19_mirror_parses_direct_usb_and_rejects_tcpip_selection() {
    assert!(!parse_args_from(&[]).unwrap().direct_usb);
    assert!(
        parse_args_from(&["--direct-usb".to_owned()])
            .unwrap()
            .direct_usb
    );
    assert!(
        parse_args_from(&["--direct-usb".to_owned(), "--select-tcpip".to_owned()]).is_err()
    );
}

#[test]
fn issue_19_select_usb_adb_target_prefers_the_attached_device() {
    use crate::device::select_usb_adb_target;
    use box_adb::usb::UsbAdbDeviceInfo;

    let device = |serial: Option<&str>| UsbAdbDeviceInfo {
        serial: serial.map(str::to_owned),
        vendor_id: 0x18d1,
        product_id: 0x4ee7,
        manufacturer: None,
        product: None,
        interface_number: 0,
    };

    assert_eq!(
        select_usb_adb_target(&[], None).unwrap_err(),
        "No USB device found"
    );
    assert_eq!(
        select_usb_adb_target(&[device(Some("A"))], None).unwrap(),
        "A"
    );
    let multiple =
        select_usb_adb_target(&[device(Some("A")), device(Some("B"))], None).unwrap_err();
    assert!(multiple.contains("Multiple"), "{multiple}");
    assert_eq!(
        select_usb_adb_target(&[device(Some("A"))], Some("A")).unwrap(),
        "A"
    );
    assert!(select_usb_adb_target(&[device(Some("A"))], Some("B")).is_err());
    // Entries without a serial number cannot be selected.
    assert!(select_usb_adb_target(&[device(None)], None).is_err());
}
