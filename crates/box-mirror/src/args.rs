//! Command-line arguments and cleanup guard for `box-mirror`.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use box_adb::AdbClient;
use box_proto::{
    AudioDirection, CameraFacing, HidDeviceKind, MirrorVideoConfig, NewDisplay, VideoSource,
    parse_video_size,
};

/// How keyboard, mouse and gamepad input reaches the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputMode {
    /// Inject events through the Android input manager (default with ADB).
    Sdk,
    /// Expose a virtual HID device to Android through `/dev/uhid`.
    Uhid,
    /// Expose a USB HID device through the Android Open Accessory protocol (OTG only).
    Aoa,
    Disabled,
}

impl InputMode {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "sdk" => Ok(Self::Sdk),
            "uhid" => Ok(Self::Uhid),
            "aoa" => Ok(Self::Aoa),
            "disabled" => Ok(Self::Disabled),
            other => Err(format!(
                "unsupported input mode {other:?} (expected sdk, uhid, aoa or disabled)"
            )),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Sdk => "sdk",
            Self::Uhid => "uhid",
            Self::Aoa => "aoa",
            Self::Disabled => "disabled",
        }
    }
}

/// Keyboard / mouse / gamepad input selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MirrorInputConfig {
    pub(crate) keyboard: InputMode,
    pub(crate) mouse: InputMode,
    pub(crate) gamepad: InputMode,
}

impl Default for MirrorInputConfig {
    fn default() -> Self {
        Self {
            keyboard: InputMode::Sdk,
            mouse: InputMode::Sdk,
            gamepad: InputMode::Disabled,
        }
    }
}

impl MirrorInputConfig {
    /// HID devices that must be opened on the device for the `--*-=uhid` modes.
    pub(crate) fn uhid_devices(self) -> Vec<HidDeviceKind> {
        let mut devices = Vec::new();
        if self.keyboard == InputMode::Uhid {
            devices.push(HidDeviceKind::Keyboard);
        }
        if self.mouse == InputMode::Uhid {
            devices.push(HidDeviceKind::Mouse);
        }
        if self.gamepad == InputMode::Uhid {
            devices.push(HidDeviceKind::Gamepad);
        }
        devices
    }
}

/// Where the forwarded device audio comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AudioSource {
    /// Microphone capture (the only source the device agent implements today).
    #[default]
    Mic,
    /// Whole-device playback capture (needs MediaProjection on the device).
    Output,
}

impl AudioSource {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "mic" => Ok(Self::Mic),
            "output" | "playback" => Ok(Self::Output),
            other => Err(format!(
                "unsupported audio source {other:?} (expected mic, output or playback)"
            )),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Mic => "mic",
            Self::Output => "output",
        }
    }

    /// Direction sent to the device agent in [`box_proto::ControlMsg::AudioConfig`].
    pub(crate) fn direction(self) -> AudioDirection {
        match self {
            Self::Mic => AudioDirection::Uplink,
            Self::Output => AudioDirection::Downlink,
        }
    }
}

/// When to wait for Enter after a mirror session ends (`--pause-on-exit`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PauseOnExit {
    #[default]
    False,
    True,
    IfError,
}

impl PauseOnExit {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "true" => Ok(Self::True),
            "false" => Ok(Self::False),
            "if-error" => Ok(Self::IfError),
            other => Err(format!(
                "unsupported --pause-on-exit mode {other:?} (expected true, false or if-error)"
            )),
        }
    }

    pub(crate) fn should_pause(self, failed: bool) -> bool {
        match self {
            Self::False => false,
            Self::True => true,
            Self::IfError => failed,
        }
    }
}

/// Pause-on-exit mode requested on the command line (the last occurrence wins).
/// The binary uses this to pause even when argument parsing fails.
pub(crate) fn requested_pause_on_exit(args: &[String]) -> PauseOnExit {
    let mut mode = PauseOnExit::False;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--pause-on-exit" {
            match args.get(i + 1).filter(|value| !value.starts_with('-')) {
                Some(value) => {
                    mode = PauseOnExit::parse(value).unwrap_or(PauseOnExit::True);
                    i += 1;
                }
                None => mode = PauseOnExit::True,
            }
        } else if let Some(value) = arg.strip_prefix("--pause-on-exit=") {
            mode = PauseOnExit::parse(value).unwrap_or(PauseOnExit::True);
        }
        i += 1;
    }
    mode
}

/// App to start once the mirror session is up (`--start-app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartApp {
    /// Package name, or app-name prefix when `by_name`.
    pub(crate) name: String,
    /// `+` prefix: force-stop the app before starting it.
    pub(crate) force_stop: bool,
    /// `?` prefix: match the name against installed app labels.
    pub(crate) by_name: bool,
}

impl StartApp {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let mut rest = raw.trim();
        let force_stop = rest.starts_with('+');
        if force_stop {
            rest = &rest[1..];
        }
        let by_name = rest.starts_with('?');
        if by_name {
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return Err("--start-app requires a package name or '?app-name'".to_owned());
        }
        Ok(Self {
            name: rest.to_owned(),
            force_stop,
            by_name,
        })
    }
}

#[derive(Debug)]
pub(crate) struct MirrorArgs {
    pub(crate) serial: Option<String>,
    pub(crate) screen_off: bool,
    pub(crate) stay_awake: bool,
    pub(crate) show_touches: bool,
    pub(crate) always_on_top: bool,
    pub(crate) select_usb: bool,
    pub(crate) select_tcpip: bool,
    pub(crate) no_audio: bool,
    pub(crate) audio_source: AudioSource,
    pub(crate) no_video: bool,
    pub(crate) max_size: u16,
    pub(crate) max_fps: Option<usize>,
    pub(crate) window_title: Option<String>,
    pub(crate) record_path: Option<String>,
    pub(crate) keymap_path: Option<String>,
    pub(crate) list_displays: bool,
    pub(crate) video: MirrorVideoConfig,
    pub(crate) otg: bool,
    pub(crate) input: MirrorInputConfig,
    pub(crate) start_app: Option<StartApp>,
    pub(crate) pause_on_exit: PauseOnExit,
    pub(crate) power_off_on_close: bool,
    pub(crate) no_cleanup: bool,
    pub(crate) keep_active: bool,
    pub(crate) clipboard_autosync: bool,
    pub(crate) legacy_paste: bool,
    pub(crate) print_fps: bool,
    pub(crate) no_window: bool,
    pub(crate) v4l2_sink: Option<String>,
    pub(crate) direct_usb: bool,
}

fn parse_display_id(raw: &str) -> Result<i32, String> {
    if raw.is_empty() || raw.starts_with('-') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid value for --display-id: {raw}"));
    }
    raw.parse::<i32>()
        .map_err(|_| format!("invalid value for --display-id: {raw}"))
}

fn parse_video_source(raw: &str) -> Result<VideoSource, String> {
    VideoSource::parse(raw).map_err(|error| format!("invalid value for --video-source: {raw} ({error})"))
}

fn parse_camera_facing(raw: &str) -> Result<CameraFacing, String> {
    CameraFacing::parse(raw)
        .map_err(|error| format!("invalid value for --camera-facing: {raw} ({error})"))
}

fn parse_camera_size(raw: &str) -> Result<(u32, u32), String> {
    parse_video_size(raw)
        .map_err(|error| format!("invalid value for --camera-size: {raw} ({error})"))
}

fn parse_new_display(raw: &str) -> Result<NewDisplay, String> {
    NewDisplay::parse(raw)
        .map_err(|error| format!("invalid value for --new-display: {raw} ({error})"))
}

fn parse_input_mode(flag: &str, raw: &str) -> Result<InputMode, String> {
    InputMode::parse(raw).map_err(|error| format!("invalid value for {flag}: {raw} ({error})"))
}

fn parse_audio_source(raw: &str) -> Result<AudioSource, String> {
    AudioSource::parse(raw).map_err(|error| format!("invalid value for --audio-source: {raw} ({error})"))
}

fn validate_audio_and_video(out: &MirrorArgs) -> Result<(), String> {
    if out.audio_source == AudioSource::Output {
        return Err(format!(
            "--audio-source={} is not supported yet: box-mirror only captures the device microphone (use --audio-source=mic)",
            out.audio_source.as_str()
        ));
    }
    // OTG mode never opens a video stream, so --no-video is redundant there.
    if out.no_video && !out.otg {
        if out.no_audio {
            return Err("--no-video requires audio (pass --audio or --audio-source=mic)".to_owned());
        }
        if out.record_path.is_some() {
            return Err("--no-video cannot be used with --record".to_owned());
        }
        if out.video != MirrorVideoConfig::default() {
            return Err("--no-video cannot be used with display or camera options".to_owned());
        }
    }
    if out.v4l2_sink.is_some() {
        if !cfg!(target_os = "linux") {
            return Err("--v4l2-sink is only supported on Linux".to_owned());
        }
        if out.no_video {
            return Err("--v4l2-sink cannot be used with --no-video".to_owned());
        }
    }
    if out.direct_usb && out.select_tcpip {
        return Err("--direct-usb cannot be used with --select-tcpip".to_owned());
    }
    Ok(())
}

fn validate_input_modes(out: &MirrorArgs) -> Result<(), String> {
    if out.otg {
        for (flag, mode) in [
            ("--keyboard", out.input.keyboard),
            ("--mouse", out.input.mouse),
            ("--gamepad", out.input.gamepad),
        ] {
            if !matches!(mode, InputMode::Aoa | InputMode::Disabled) {
                return Err(format!(
                    "in OTG mode, {flag} only supports aoa or disabled (got {})",
                    mode.as_str()
                ));
            }
        }
        if out.input.keyboard == InputMode::Disabled
            && out.input.mouse == InputMode::Disabled
            && out.input.gamepad == InputMode::Disabled
        {
            return Err("cannot disable all inputs in OTG mode".to_owned());
        }
        if !out.no_audio {
            return Err("--otg cannot be used with --audio".to_owned());
        }
        if out.record_path.is_some() {
            return Err("--otg cannot be used with --record".to_owned());
        }
        if out.list_displays {
            return Err("--otg cannot be used with --list-displays".to_owned());
        }
        if out.video != MirrorVideoConfig::default() {
            return Err("--otg cannot be used with display or camera options".to_owned());
        }
        if out.screen_off || out.stay_awake || out.show_touches {
            return Err(
                "--otg cannot be used with --screen-off, --stay-awake or --show-touches"
                    .to_owned(),
            );
        }
        if out.start_app.is_some() {
            return Err("--otg cannot be used with --start-app".to_owned());
        }
        if out.keep_active {
            return Err("--otg cannot be used with --keep-active".to_owned());
        }
        if out.power_off_on_close {
            return Err("--otg cannot be used with --power-off-on-close".to_owned());
        }
        if out.no_window {
            return Err("--otg cannot be used with --no-window".to_owned());
        }
        if out.v4l2_sink.is_some() {
            return Err("--otg cannot be used with --v4l2-sink".to_owned());
        }
    } else {
        for (flag, mode) in [
            ("--keyboard", out.input.keyboard),
            ("--mouse", out.input.mouse),
            ("--gamepad", out.input.gamepad),
        ] {
            if mode == InputMode::Aoa {
                return Err(format!("{flag}=aoa requires --otg"));
            }
        }
    }
    Ok(())
}

fn looks_like_display_spec(raw: &str) -> bool {
    !raw.is_empty()
        && (raw.starts_with('/') || raw.contains(['x', 'X']))
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'x' | b'X' | b'/'))
}

pub(crate) struct MirrorCleanupGuard {
    pub(crate) adb: AdbClient,
    pub(crate) serial: String,
    pub(crate) restore_stay_awake: Option<Option<String>>,
    pub(crate) restore_show_touches: Option<Option<String>>,
    pub(crate) stop_flag: Arc<AtomicBool>,
    pub(crate) video_join: Option<thread::JoinHandle<()>>,
    pub(crate) kill_legacy_server: bool,
    /// `--no-cleanup`: leave the device state (settings, server) as it is.
    pub(crate) no_cleanup: bool,
}

impl Drop for MirrorCleanupGuard {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.video_join.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(box_proto::shm::shm_frame_path(&self.serial));
        if self.no_cleanup {
            return;
        }
        if let Some(prev_opt) = self.restore_show_touches.take() {
            let val = prev_opt
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or("0");
            let _ = self
                .adb
                .shell(&self.serial, &format!("settings put system show_touches {val}"));
        }
        if let Some(prev_opt) = self.restore_stay_awake.take() {
            let val = prev_opt
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or("0");
            let _ = self.adb.shell(
                &self.serial,
                &format!("settings put global stay_on_while_plugged_in {val}"),
            );
        }
        if self.kill_legacy_server {
            let _ = self
                .adb
                .shell(&self.serial, "pkill -f '[c]om.bizbox.boxagent.Server' || true");
        }
    }
}

pub(crate) fn parse_args_from(args: &[String]) -> Result<MirrorArgs, String> {
    let mut out = MirrorArgs {
        serial: None,
        screen_off: false,
        stay_awake: false,
        show_touches: false,
        always_on_top: false,
        select_usb: false,
        select_tcpip: false,
        no_audio: true,
        audio_source: AudioSource::Mic,
        no_video: false,
        max_size: 1280,
        max_fps: None,
        window_title: None,
        record_path: None,
        keymap_path: None,
        list_displays: false,
        video: MirrorVideoConfig::default(),
        otg: false,
        input: MirrorInputConfig::default(),
        start_app: None,
        pause_on_exit: PauseOnExit::False,
        power_off_on_close: false,
        no_cleanup: false,
        keep_active: false,
        clipboard_autosync: true,
        legacy_paste: false,
        print_fps: false,
        no_window: false,
        v4l2_sink: None,
        direct_usb: false,
    };
    let mut keyboard: Option<InputMode> = None;
    let mut mouse: Option<InputMode> = None;
    let mut gamepad: Option<InputMode> = None;
    let mut keyboard_auto = false;
    let mut mouse_auto = false;
    let mut gamepad_auto = false;
    let mut i = 0;
    while i < args.len() {
        let cur = args[i].as_str();
        match cur {
            "--otg" => out.otg = true,
            "--keyboard" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                keyboard = Some(parse_input_mode("--keyboard", val)?);
                i += 1;
            }
            "--mouse" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                mouse = Some(parse_input_mode("--mouse", val)?);
                i += 1;
            }
            "--gamepad" => match args.get(i + 1).map(String::as_str) {
                Some(val) if matches!(val, "sdk" | "uhid" | "aoa" | "disabled") => {
                    gamepad = Some(parse_input_mode("--gamepad", val)?);
                    i += 1;
                }
                _ => gamepad_auto = true,
            },
            "-K" => keyboard_auto = true,
            "-M" => mouse_auto = true,
            "-G" => gamepad_auto = true,
            "--screen-off" | "--turn-screen-off" | "-S" => out.screen_off = true,
            "--stay-awake" | "-w" => out.stay_awake = true,
            "--show-touches" | "-t" => out.show_touches = true,
            "--always-on-top" => out.always_on_top = true,
            "--select-usb" | "-d" => out.select_usb = true,
            "--select-tcpip" | "-e" => out.select_tcpip = true,
            "--audio" => out.no_audio = false,
            "--no-audio" | "--no-audio-playback" => out.no_audio = true,
            "--audio-source" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.audio_source = parse_audio_source(val)?;
                out.no_audio = false;
                i += 1;
            }
            "--no-video" => out.no_video = true,
            "--start-app" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.start_app = Some(StartApp::parse(val)?);
                i += 1;
            }
            "--pause-on-exit" => match args.get(i + 1) {
                Some(value) if !value.starts_with('-') => {
                    out.pause_on_exit = PauseOnExit::parse(value)?;
                    i += 1;
                }
                _ => out.pause_on_exit = PauseOnExit::True,
            },
            "--power-off-on-close" => out.power_off_on_close = true,
            "--no-cleanup" => out.no_cleanup = true,
            "--keep-active" => out.keep_active = true,
            "--clipboard-autosync" => out.clipboard_autosync = true,
            "--no-clipboard-autosync" => out.clipboard_autosync = false,
            "--legacy-paste" => out.legacy_paste = true,
            "--print-fps" => out.print_fps = true,
            "--no-window" => out.no_window = true,
            "--v4l2-sink" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.v4l2_sink = Some(val.clone());
                i += 1;
            }
            "--direct-usb" => out.direct_usb = true,
            "--list-displays" => out.list_displays = true,
            "--new-display" => {
                if let Some(val) = args.get(i + 1)
                    && looks_like_display_spec(val)
                {
                    out.video.new_display = Some(parse_new_display(val)?);
                    i += 1;
                } else {
                    out.video.new_display = Some(NewDisplay::default());
                }
            }
            "--display-id" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.video.display_id = Some(parse_display_id(val)?);
                i += 1;
            }
            "--video-source" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.video.video_source = parse_video_source(val)?;
                i += 1;
            }
            "--camera-facing" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.video.camera_facing = Some(parse_camera_facing(val)?);
                i += 1;
            }
            "--camera-size" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.video.camera_size = Some(parse_camera_size(val)?);
                i += 1;
            }
            "--no-playback" => {
                eprintln!("box-mirror: warning: --no-playback (headless mode) is not yet supported");
            }
            "--serial" | "-s" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.serial = Some(val.clone());
                i += 1;
            }
            "--max-size" | "-m" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.max_size = val
                    .parse()
                    .map_err(|_| format!("invalid value for {cur}: {val}"))?;
                i += 1;
            }
            "--max-fps" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.max_fps = Some(
                    val.parse()
                        .map_err(|_| format!("invalid value for {cur}: {val}"))?,
                );
                i += 1;
            }
            "--window-title" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.window_title = Some(val.clone());
                i += 1;
            }
            "--record" | "-r" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.record_path = Some(val.clone());
                i += 1;
            }
            "--keymap" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| format!("missing value for {cur}"))?;
                out.keymap_path = Some(val.clone());
                i += 1;
            }
            // Known scrcpy flags that take a value argument: consume their value so it cannot hijack `serial`.
            flag @ ("-b" | "--video-bit-rate" | "--bit-rate" | "--port" | "--tcpip" | "--crop"
            | "--orientation") => {
                eprintln!("box-mirror: warning: {flag} is not yet supported");
                if i + 1 < args.len() && !args[i + 1].starts_with('-') {
                    i += 1;
                }
            }
            s if s.starts_with("--video-bit-rate=")
                || s.starts_with("--bit-rate=")
                || s.starts_with("--port=")
                || s.starts_with("--tcpip=")
                || s.starts_with("--crop=")
                || s.starts_with("--orientation=") =>
            {
                let flag = s.split('=').next().unwrap_or(s);
                eprintln!("box-mirror: warning: {flag} is not yet supported");
            }
            s if s.starts_with("--serial=") => out.serial = Some(s["--serial=".len()..].to_owned()),
            s if s.starts_with("--max-size=") => {
                let raw = &s["--max-size=".len()..];
                out.max_size = raw
                    .parse()
                    .map_err(|_| format!("invalid value for --max-size: {raw}"))?;
            }
            s if s.starts_with("--max-fps=") => {
                let raw = &s["--max-fps=".len()..];
                out.max_fps = Some(
                    raw.parse()
                        .map_err(|_| format!("invalid value for --max-fps: {raw}"))?,
                );
            }
            s if s.starts_with("--window-title=") => {
                out.window_title = Some(s["--window-title=".len()..].to_owned());
            }
            s if s.starts_with("--record=") => out.record_path = Some(s["--record=".len()..].to_owned()),
            s if s.starts_with("--keymap=") => out.keymap_path = Some(s["--keymap=".len()..].to_owned()),
            s if s.starts_with("--display-id=") => {
                out.video.display_id = Some(parse_display_id(&s["--display-id=".len()..])?);
            }
            s if s.starts_with("--new-display=") => {
                out.video.new_display = Some(parse_new_display(&s["--new-display=".len()..])?);
            }
            s if s.starts_with("--video-source=") => {
                out.video.video_source = parse_video_source(&s["--video-source=".len()..])?;
            }
            s if s.starts_with("--camera-facing=") => {
                out.video.camera_facing = Some(parse_camera_facing(&s["--camera-facing=".len()..])?);
            }
            s if s.starts_with("--camera-size=") => {
                out.video.camera_size = Some(parse_camera_size(&s["--camera-size=".len()..])?);
            }
            s if s.starts_with("--keyboard=") => {
                keyboard = Some(parse_input_mode(
                    "--keyboard",
                    &s["--keyboard=".len()..],
                )?);
            }
            s if s.starts_with("--mouse=") => {
                mouse = Some(parse_input_mode("--mouse", &s["--mouse=".len()..])?);
            }
            s if s.starts_with("--gamepad=") => {
                gamepad = Some(parse_input_mode(
                    "--gamepad",
                    &s["--gamepad=".len()..],
                )?);
            }
            s if s.starts_with("--audio-source=") => {
                out.audio_source = parse_audio_source(&s["--audio-source=".len()..])?;
                out.no_audio = false;
            }
            s if s.starts_with("--start-app=") => {
                out.start_app = Some(StartApp::parse(&s["--start-app=".len()..])?);
            }
            s if s.starts_with("--pause-on-exit=") => {
                out.pause_on_exit = PauseOnExit::parse(&s["--pause-on-exit=".len()..])?;
            }
            s if s.starts_with("-m") && s.len() > 2 => {
                let raw = &s[2..];
                out.max_size = raw
                    .parse()
                    .map_err(|_| format!("invalid value for -m: {raw}"))?;
            }
            s if s.starts_with("-s") && s.len() > 2 => {
                out.serial = Some(s[2..].to_owned());
            }
            s if s.starts_with("-r") && s.len() > 2 => {
                out.record_path = Some(s[2..].to_owned());
            }
            s if s.starts_with('-') && !s.starts_with("--") && s.len() > 2
                && s[1..].chars().all(|c| matches!(c, 'S' | 'w' | 't' | 'd' | 'e')) =>
            {
                for c in s[1..].chars() {
                    match c {
                        'S' => out.screen_off = true,
                        'w' => out.stay_awake = true,
                        't' => out.show_touches = true,
                        'd' => out.select_usb = true,
                        'e' => out.select_tcpip = true,
                        _ => {}
                    }
                }
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option: {other}"));
            }
            other if out.serial.is_none() => {
                out.serial = Some(other.to_owned());
            }
            other => {
                return Err(format!("unexpected argument: {other}"));
            }
        }
        i += 1;
    }
    out.input = MirrorInputConfig {
        keyboard: keyboard
            .or_else(|| {
                keyboard_auto.then_some(if out.otg {
                    InputMode::Aoa
                } else {
                    InputMode::Uhid
                })
            })
            .unwrap_or(if out.otg {
                InputMode::Aoa
            } else {
                InputMode::Sdk
            }),
        mouse: mouse
            .or_else(|| {
                mouse_auto.then_some(if out.otg {
                    InputMode::Aoa
                } else {
                    InputMode::Uhid
                })
            })
            .unwrap_or(if out.otg {
                InputMode::Aoa
            } else {
                InputMode::Sdk
            }),
        gamepad: gamepad
            .or_else(|| {
                gamepad_auto.then_some(if out.otg {
                    InputMode::Aoa
                } else {
                    InputMode::Uhid
                })
            })
            .unwrap_or(InputMode::Disabled),
    };
    validate_input_modes(&out)?;
    validate_audio_and_video(&out)?;
    out.video.validate()?;
    Ok(out)
}
