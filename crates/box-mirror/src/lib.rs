//! Cross-platform native GUI mirror (`box-mirror`) using Apple VideoToolbox (macOS) or
//! static OpenH264 (Windows/Linux) + minifb + cpal + arboard + box-adb.

pub mod gpu;
mod keymap;
#[cfg(test)]
#[path = "../../../benchmarks/mirror.rs"]
mod microbench;

use std::collections::VecDeque;
use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use box_adb::{
    AdbClient, default_alias_path, load_aliases_checked, resolve_target,
};
use box_device_client::RemoteClient;
use box_device_proto::{
    AudioPacket, ControlMsg, DisplayPowerMode, TouchAction, VideoPacket,
};

#[cfg(target_os = "macos")]
mod vt {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct VtDecoder(c_void);

    #[allow(dead_code)]
    unsafe extern "C" {
        pub fn vt_decoder_new() -> *mut VtDecoder;
        pub fn vt_decoder_free(dec: *mut VtDecoder);
        pub fn vt_decoder_configure(dec: *mut VtDecoder, annexb: *const u8, len: usize) -> i32;
        pub fn vt_decoder_decode(dec: *mut VtDecoder, annexb: *const u8, len: usize) -> i32;
        pub fn vt_decoder_frame_ptr(dec: *const VtDecoder, w: *mut i32, h: *mut i32) -> *const u32;
        pub fn vt_annexb_avcc_size(annexb: *const u8, len: usize, out_avcc_len: *mut usize) -> i32;
        pub fn vt_annexb_to_avcc(
            annexb: *const u8,
            len: usize,
            out_buf: *mut *mut u8,
            out_len: *mut usize,
        ) -> i32;
        pub fn vt_avcc_free(buf: *mut u8);
    }

    pub struct VideoDecoder {
        raw: *mut VtDecoder,
    }

    unsafe impl Send for VideoDecoder {}

    impl VideoDecoder {
        pub fn new() -> Option<Self> {
            let raw = unsafe { vt_decoder_new() };
            if raw.is_null() { None } else { Some(Self { raw }) }
        }

        pub fn configure(&mut self, annexb: &[u8]) -> Result<(), i32> {
            let rc = unsafe { vt_decoder_configure(self.raw, annexb.as_ptr(), annexb.len()) };
            if rc == 0 { Ok(()) } else { Err(rc) }
        }

        pub fn decode(&mut self, annexb: &[u8]) -> Result<Option<(usize, usize, Vec<u32>)>, i32> {
            let rc = unsafe { vt_decoder_decode(self.raw, annexb.as_ptr(), annexb.len()) };
            if rc < 0 {
                return Err(rc);
            }
            if rc == 0 {
                let mut w = 0i32;
                let mut h = 0i32;
                let ptr = unsafe { vt_decoder_frame_ptr(self.raw, &mut w, &mut h) };
                if !ptr.is_null() && w > 0 && h > 0 {
                    let count = (w as usize) * (h as usize);
                    let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
                    return Ok(Some((w as usize, h as usize, slice.to_vec())));
                }
            }
            Ok(None)
        }
    }

    impl Drop for VideoDecoder {
        fn drop(&mut self) {
            unsafe { vt_decoder_free(self.raw) };
        }
    }

    impl super::FrameDecoder for VideoDecoder {
        fn configure(&mut self, sps_pps: &[u8]) -> Result<(), String> {
            VideoDecoder::configure(self, sps_pps)
                .map_err(|code| format!("videotoolbox configure error {code}"))
        }

        fn decode(&mut self, annexb: &[u8]) -> Result<Option<(usize, usize, Vec<u32>)>, String> {
            VideoDecoder::decode(self, annexb)
                .map_err(|code| format!("videotoolbox decode error {code}"))
        }
    }
}

trait FrameDecoder: Send {
    fn configure(&mut self, sps_pps: &[u8]) -> Result<(), String>;
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<(usize, usize, Vec<u32>)>, String>;
}

#[cfg(not(target_os = "macos"))]
mod sw {
    use openh264::decoder::Decoder;
    use openh264::formats::YUVSource;

    pub struct OpenH264Decoder {
        inner: Decoder,
        rgb_scratch: Vec<u8>,
    }

    impl OpenH264Decoder {
        pub fn new() -> Option<Self> {
            let inner = Decoder::new().ok()?;
            Some(Self {
                inner,
                rgb_scratch: Vec::new(),
            })
        }
    }

    impl super::FrameDecoder for OpenH264Decoder {
        fn configure(&mut self, sps_pps: &[u8]) -> Result<(), String> {
            let _ = self
                .inner
                .decode(sps_pps)
                .map_err(|e| format!("openh264 configure failed: {e}"))?;
            Ok(())
        }

        fn decode(&mut self, annexb: &[u8]) -> Result<Option<(usize, usize, Vec<u32>)>, String> {
            let Some(yuv) = self
                .inner
                .decode(annexb)
                .map_err(|e| format!("openh264 decode failed: {e}"))?
            else {
                return Ok(None);
            };
            let (w, h) = yuv.dimensions();
            let rgb_len = w * h * 3;
            if self.rgb_scratch.len() != rgb_len {
                self.rgb_scratch.resize(rgb_len, 0);
            }
            yuv.write_rgb8(&mut self.rgb_scratch);
            let pixels: Vec<u32> = self
                .rgb_scratch
                .as_chunks::<3>()
                .0
                .iter()
                .map(|px| ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | (px[2] as u32))
                .collect();
            Ok(Some((w, h, pixels)))
        }
    }
}

fn create_platform_decoder() -> Option<Box<dyn FrameDecoder>> {
    #[cfg(target_os = "macos")]
    {
        vt::VideoDecoder::new().map(|d| Box::new(d) as Box<dyn FrameDecoder>)
    }
    #[cfg(not(target_os = "macos"))]
    {
        sw::OpenH264Decoder::new().map(|d| Box::new(d) as Box<dyn FrameDecoder>)
    }
}

fn host_clipboard_get() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

fn host_clipboard_set(text: &str) {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_text(text.to_owned());
    }
}

const BAR_HEIGHT: usize = 48;
const META_SHIFT_ON: i32 = 0x1;
const META_CTRL_ON: i32 = 0x1000;

fn compute_key_metastate(ctrl_or_cmd: bool, shift: bool) -> i32 {
    let mut meta = 0;
    if ctrl_or_cmd {
        meta |= META_CTRL_ON;
    }
    if shift {
        meta |= META_SHIFT_ON;
    }
    meta
}

#[cfg(any(target_os = "macos", test))]
fn is_window_close_shortcut(cmd_held: bool, key: minifb::Key) -> bool {
    cmd_held && matches!(key, minifb::Key::Q | minifb::Key::W)
}

fn is_window_close_shortcut_os(alt_held: bool, cmd_held: bool, key: minifb::Key) -> bool {
    #[cfg(target_os = "macos")]
    {
        let _ = alt_held;
        is_window_close_shortcut(cmd_held, key)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = cmd_held;
        alt_held && key == minifb::Key::F4
    }
}

fn should_repeat_key(alt_held: bool, cmd_or_ctrl_held: bool, _shift_held: bool) -> bool {
    !alt_held && !cmd_or_ctrl_held
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickAction {
    Back,
    Home,
    ToggleScreen,
    Screenshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShortcutAction {
    ScreenOff,
    ScreenOn,
    Home,
    Back,
    AppSwitch,
    Power,
    ExpandNotifications,
    CollapseNotifications,
}

fn quick_bar_hit_test(nx: f32, ny: f32, total_h: usize) -> Option<QuickAction> {
    let bar_start = (total_h.saturating_sub(BAR_HEIGHT)) as f32 / total_h.max(1) as f32;
    if ny < bar_start {
        return None;
    }
    if nx < 0.25 {
        Some(QuickAction::Back)
    } else if nx < 0.50 {
        Some(QuickAction::Home)
    } else if nx < 0.75 {
        Some(QuickAction::ToggleScreen)
    } else {
        Some(QuickAction::Screenshot)
    }
}

fn match_shortcut(mod_held: bool, shift_held: bool, key_code: char) -> Option<ShortcutAction> {
    if !mod_held {
        return None;
    }
    match (key_code, shift_held) {
        ('o', false) => Some(ShortcutAction::ScreenOff),
        ('o', true) => Some(ShortcutAction::ScreenOn),
        ('h', _) => Some(ShortcutAction::Home),
        ('b', _) => Some(ShortcutAction::Back),
        ('s', _) => Some(ShortcutAction::AppSwitch),
        ('p', _) => Some(ShortcutAction::Power),
        ('n', false) => Some(ShortcutAction::ExpandNotifications),
        ('n', true) => Some(ShortcutAction::CollapseNotifications),
        _ => None,
    }
}

#[allow(dead_code)]
#[derive(Default)]
struct ClipboardLoopGuard {
    last_seq: u64,
    last_text: String,
}

#[allow(dead_code)]
impl ClipboardLoopGuard {
    fn should_apply(&mut self, seq: u64, text: &str) -> bool {
        if seq == self.last_seq && text == self.last_text {
            return false;
        }
        self.last_seq = seq;
        self.last_text = text.to_owned();
        true
    }
}

/// Bounded audio ring-buffer (`T9-03`): drops oldest samples above `max_samples`, outputs silence on underrun.
pub struct AudioRingBuffer {
    buf: VecDeque<i16>,
    max_samples: usize,
}

impl AudioRingBuffer {
    pub fn new(max_samples: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(max_samples),
            max_samples,
        }
    }

    pub fn push_pcm(&mut self, samples: &[i16]) {
        // Keep only the input suffix that can survive the capacity limit.
        let samples = &samples[samples.len().saturating_sub(self.max_samples)..];
        let excess = (self.buf.len() + samples.len()).saturating_sub(self.max_samples);
        self.buf.drain(..excess);
        self.buf.extend(samples.iter().copied());
    }

    pub fn pop_into(&mut self, out: &mut [i16]) {
        let copied = out.len().min(self.buf.len());
        let (data, silence) = out.split_at_mut(copied);
        let (first, second) = self.buf.as_slices();
        let (front, wrapped) = data.split_at_mut(first.len().min(copied));
        front.copy_from_slice(&first[..front.len()]);
        wrapped.copy_from_slice(&second[..wrapped.len()]);
        silence.fill(0);
        self.buf.drain(..copied);
    }
}

/// Compute symmetric 2-finger pinch coordinates clamped to `[0..w, 0..h]` (`T9-07`).
pub fn pinch_points(cx: i32, cy: i32, half_span: i32, phys_w: i32, phys_h: i32) -> ((i32, i32), (i32, i32)) {
    let p1x = (cx - half_span).clamp(0, phys_w.saturating_sub(1));
    let p1y = (cy - half_span).clamp(0, phys_h.saturating_sub(1));
    let p2x = (cx + half_span).clamp(0, phys_w.saturating_sub(1));
    let p2y = (cy + half_span).clamp(0, phys_h.saturating_sub(1));
    ((p1x, p1y), (p2x, p2y))
}

fn draw_quick_bar(buf: &mut [u32], width: usize, video_h: usize, screen_is_off: bool) {
    if width == 0 {
        return;
    }

    let colors = [
        0x0026_2B33u32,
        0x002E_3440u32,
        if screen_is_off { 0x003B_82F6 } else { 0x0026_2B33 },
        0x002E_3440u32,
    ];
    let border = 0x004C_566A;
    let offset = video_h * width;
    let bar = &mut buf[offset..offset + BAR_HEIGHT * width];
    let (top, rest) = bar.split_at_mut(width);
    top.fill(border);

    // floor(4x / width) first reaches zone i at ceil(i * width / 4).
    let (row, rest) = rest.split_at_mut(width);
    for (zone, color) in colors.into_iter().enumerate() {
        let start = (zone * width).div_ceil(4);
        let end = ((zone + 1) * width).div_ceil(4);
        let segment = &mut row[start..end];
        if start == 0 {
            segment.fill(color);
        } else if let Some((first, rest)) = segment.split_first_mut() {
            *first = border;
            rest.fill(color);
        }
    }
    for dest in rest.chunks_exact_mut(width) {
        dest.copy_from_slice(row);
    }
}

fn read_video_packet<R: Read>(stream: &mut R) -> io::Result<VideoPacket> {
    let mut hdr = [0u8; 21];
    stream.read_exact(&mut hdr)?;
    let (width, height, pts_us, is_config, is_keyframe, len) =
        VideoPacket::decode_header(&hdr)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok(VideoPacket {
        width,
        height,
        pts_us,
        is_config,
        is_keyframe,
        payload,
    })
}

fn read_audio_packet<R: Read>(stream: &mut R) -> io::Result<AudioPacket> {
    let mut hdr = [0u8; 21];
    stream.read_exact(&mut hdr)?;
    let (sample_rate, channels, pts_us, len) = AudioPacket::decode_header(&hdr)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok(AudioPacket {
        sample_rate,
        channels,
        pts_us,
        payload,
    })
}

fn push_if_needed(adb: &AdbClient, serial: &str, local: &Path, remote: &str, mode: u32) -> Result<(), String> {
    let data = fs::read(local).map_err(|e| format!("read {}: {e}", local.display()))?;
    if let Ok(Some((_m, size, _mt))) = adb.sync_stat(serial, remote)
        && size as usize == data.len()
    {
        return Ok(());
    }
    adb.sync_send(serial, remote, mode, 1_700_000_000, &data)
        .map_err(|e| format!("sync_send {remote}: {e}"))
}

fn query_wm_size(adb: &AdbClient, serial: &str) -> (f32, f32) {
    if let Ok(out) = adb.shell(serial, "wm size") {
        for line in out.lines().rev() {
            if let Some(dim) = line.split(':').nth(1)
                && let Some((w, h)) = dim.trim().split_once('x')
                && let (Ok(pw), Ok(ph)) = (w.parse::<f32>(), h.parse::<f32>())
            {
                return (pw, ph);
            }
        }
    }
    (1080.0, 2340.0)
}

fn map_minifb_key(k: minifb::Key) -> Option<i32> {
    use minifb::Key;
    match k {
        Key::A => Some(29), Key::B => Some(30), Key::C => Some(31), Key::D => Some(32),
        Key::E => Some(33), Key::F => Some(34), Key::G => Some(35), Key::H => Some(36),
        Key::I => Some(37), Key::J => Some(38), Key::K => Some(39), Key::L => Some(40),
        Key::M => Some(41), Key::N => Some(42), Key::O => Some(43), Key::P => Some(44),
        Key::Q => Some(45), Key::R => Some(46), Key::S => Some(47), Key::T => Some(48),
        Key::U => Some(49), Key::V => Some(50), Key::W => Some(51), Key::X => Some(52),
        Key::Y => Some(53), Key::Z => Some(54),
        Key::Key0 => Some(7), Key::Key1 => Some(8), Key::Key2 => Some(9), Key::Key3 => Some(10),
        Key::Key4 => Some(11), Key::Key5 => Some(12), Key::Key6 => Some(13), Key::Key7 => Some(14),
        Key::Key8 => Some(15), Key::Key9 => Some(16),
        Key::Space => Some(62),
        Key::Tab => Some(61),
        Key::Enter => Some(66),
        Key::Backspace => Some(67),
        Key::Delete => Some(112),
        Key::Escape => Some(111),
        Key::Up => Some(19),
        Key::Down => Some(20),
        Key::Left => Some(21),
        Key::Right => Some(22),
        Key::Comma => Some(55),
        Key::Period => Some(56),
        Key::Backquote => Some(68),
        Key::Minus => Some(69),
        Key::Equal => Some(70),
        Key::LeftBracket => Some(71),
        Key::RightBracket => Some(72),
        Key::Backslash => Some(73),
        Key::Semicolon => Some(74),
        Key::Apostrophe => Some(75),
        Key::Slash => Some(76),
        _ => None,
    }
}

struct MirrorArgs {
    serial: Option<String>,
    screen_off: bool,
    stay_awake: bool,
    show_touches: bool,
    always_on_top: bool,
    select_usb: bool,
    select_tcpip: bool,
    no_audio: bool,
    max_size: u16,
    max_fps: Option<usize>,
    window_title: Option<String>,
    record_path: Option<String>,
    keymap_path: Option<String>,
}

struct MirrorCleanupGuard {
    adb: AdbClient,
    serial: String,
    restore_stay_awake: Option<Option<String>>,
    restore_show_touches: Option<Option<String>>,
    stop_flag: Arc<AtomicBool>,
    video_join: Option<thread::JoinHandle<()>>,
    kill_legacy_server: bool,
}

impl Drop for MirrorCleanupGuard {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.video_join.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(box_device_proto::shm::shm_frame_path(&self.serial));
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

fn parse_args_from(args: &[String]) -> Result<MirrorArgs, String> {
    let mut out = MirrorArgs {
        serial: None,
        screen_off: false,
        stay_awake: false,
        show_touches: false,
        always_on_top: false,
        select_usb: false,
        select_tcpip: false,
        no_audio: false,
        max_size: 1280,
        max_fps: None,
        window_title: None,
        record_path: None,
        keymap_path: None,
    };
    let mut i = 0;
    while i < args.len() {
        let cur = args[i].as_str();
        match cur {
            "--screen-off" | "--turn-screen-off" | "-S" => out.screen_off = true,
            "--stay-awake" | "-w" => out.stay_awake = true,
            "--show-touches" | "-t" => out.show_touches = true,
            "--always-on-top" => out.always_on_top = true,
            "--select-usb" | "-d" => out.select_usb = true,
            "--select-tcpip" | "-e" => out.select_tcpip = true,
            "--no-audio" | "--no-audio-playback" => out.no_audio = true,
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
            | "--orientation" | "--audio-source") => {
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
                || s.starts_with("--orientation=")
                || s.starts_with("--audio-source=") =>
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
    Ok(out)
}

fn start_legacy(
    adb: &AdbClient,
    serial: &str,
    opts: &MirrorArgs,
) -> Result<(box_adb::ForwardLease, box_adb::ForwardLease, Option<box_adb::ForwardLease>), String> {
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_owned());
    let cfg_dex = std::path::PathBuf::from(&home).join(".config/box-remote/classes.dex");
    let cfg_so = std::path::PathBuf::from(&home).join(".config/box-remote/libbox_device_agent.so");
    let dex_local = [
        Path::new("target/android-shim/classes.dex").to_path_buf(),
        cfg_dex,
    ]
    .into_iter()
    .find(|p| p.exists())
    .ok_or("classes.dex not found")?;
    let so_local = [
        Path::new("target/aarch64-linux-android/release/libbox_device_agent.so").to_path_buf(),
        cfg_so,
    ]
    .into_iter()
    .find(|p| p.exists())
    .ok_or("libbox_device_agent.so not found")?;
    push_if_needed(adb, serial, &dex_local, "/data/local/tmp/classes.dex", 0o644)?;
    push_if_needed(adb, serial, &so_local, "/data/local/tmp/libbox_device_agent.so", 0o755)?;

    let _ = adb.shell(serial, "pkill -f '[c]om.bizbox.boxagent.Server' || true");
    let ctrl_lease = adb
        .acquire_forward(serial, Some(27183), "localabstract:pixel5_remote_ctrl")
        .map_err(|e| e.to_string())?;
    let vid_lease = adb
        .acquire_forward(serial, Some(27184), "localabstract:pixel5_remote_vid")
        .map_err(|e| e.to_string())?;
    let aud_lease = if !opts.no_audio {
        adb.acquire_forward(serial, Some(27185), "localabstract:pixel5_remote_aud").ok()
    } else {
        None
    };

    let adb_bg = adb.clone();
    let serial_bg = serial.to_owned();
    let max_size = opts.max_size;
    let aud_arg_owned = if opts.no_audio { "" } else { "pixel5_remote_aud" }.to_owned();
    thread::spawn(move || {
        let _ = adb_bg.shell_long_lived(
            &serial_bg,
            &format!(
                "CLASSPATH=/data/local/tmp/classes.dex app_process / com.bizbox.boxagent.Server /data/local/tmp/libbox_device_agent.so pixel5_remote_ctrl pixel5_remote_vid '{aud_arg_owned}' {max_size}"
            ),
        );
    });

    Ok((ctrl_lease, vid_lease, aud_lease))
}

fn run_gui(opts: MirrorArgs) -> Result<(), String> {
    use minifb::{Key, KeyRepeat, MouseButton, Window, WindowOptions};

    let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
    let aliases = load_aliases_checked(&default_alias_path()).map_err(|e| e.to_string())?;
    let mut devices = adb.list_devices().map_err(|e| e.to_string())?;
    if opts.select_usb {
        devices.retain(|d| !d.serial.contains(':'));
    } else if opts.select_tcpip {
        devices.retain(|d| d.serial.contains(':'));
    }
    let env_serial = env::var("ANDROID_SERIAL").ok().filter(|s| !s.is_empty());
    let target = opts.serial.as_deref().or(env_serial.as_deref());
    let serial = resolve_target(&devices, &aliases, target).map_err(|e| e.to_string())?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let mut cleanup = MirrorCleanupGuard {
        adb: adb.clone(),
        serial: serial.clone(),
        restore_stay_awake: None,
        restore_show_touches: None,
        stop_flag: Arc::clone(&stop_flag),
        video_join: None,
        kill_legacy_server: false,
    };

    if opts.stay_awake {
        let prev = adb.shell(&serial, "settings get global stay_on_while_plugged_in").ok();
        let _ = adb.shell(&serial, "settings put global stay_on_while_plugged_in 7");
        cleanup.restore_stay_awake = Some(prev);
    }
    if opts.show_touches {
        let prev = adb.shell(&serial, "settings get system show_touches").ok();
        let _ = adb.shell(&serial, "settings put system show_touches 1");
        cleanup.restore_show_touches = Some(prev);
    }

    let embedded = box_device_client::agent::embedded()
        .map(|agent| agent.start_mirror(&adb, &serial, !opts.no_audio, u32::from(opts.max_size)))
        .transpose()?;
    let legacy = if embedded.is_none() {
        cleanup.kill_legacy_server = true;
        Some(start_legacy(&adb, &serial, &opts)?)
    } else {
        None
    };
    let (ctrl_port, vid_port, aud_port) = match (&embedded, &legacy) {
        (Some(session), _) => (
            session.control_forward.port,
            session.video_forward.port,
            session.audio_forward.as_ref().map(|lease| lease.port),
        ),
        (_, Some((ctrl, video, audio))) => (ctrl.port, video.port, audio.as_ref().map(|lease| lease.port)),
        _ => unreachable!("mirror startup selected a session"),
    };

    let mut ctrl = None;
    for _ in 0..40 {
        if let Ok(mut c) = RemoteClient::connect(("127.0.0.1", ctrl_port))
            && c.ping(1).ok() == Some(1)
        {
            ctrl = Some(c);
            break;
        }
        thread::sleep(Duration::from_millis(150));
    }
    let mut ctrl = ctrl.ok_or_else(|| "timed out waiting for device-server ctrl socket".to_owned())?;

    if opts.screen_off {
        let _ = ctrl.set_display_power(DisplayPowerMode::Off);
    }

    let mut vid_sock = None;
    for _ in 0..30 {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", vid_port)) {
            let _ = s.set_nodelay(true);
            vid_sock = Some(s);
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let vid_sock = vid_sock.ok_or_else(|| "timed out waiting for device-server video socket".to_owned())?;

    if let Some(aport) = aud_port {
        thread::spawn(move || {
            use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
            let mut aud_sock = None;
            for _ in 0..25 {
                if let Ok(s) = TcpStream::connect(("127.0.0.1", aport)) {
                    let _ = s.set_nodelay(true);
                    aud_sock = Some(s);
                    break;
                }
                thread::sleep(Duration::from_millis(120));
            }
            let Some(mut aud_sock) = aud_sock else { return };
            let ring = Arc::new(Mutex::new(AudioRingBuffer::new(48_000 * 2 / 5))); // ~200ms max
            let ring_cb = Arc::clone(&ring);

            let host = cpal::default_host();
            let _stream = host.default_output_device().and_then(|dev| {
                let cfg = cpal::StreamConfig {
                    channels: 2,
                    sample_rate: cpal::SampleRate(48_000),
                    buffer_size: cpal::BufferSize::Default,
                };
                dev.build_output_stream(
                    &cfg,
                    move |data: &mut [f32], _| {
                        let mut scratch = [0i16; 4096];
                        let n = data.len().min(scratch.len());
                        if let Ok(mut g) = ring_cb.try_lock() {
                            g.pop_into(&mut scratch[..n]);
                        }
                        for (dst, src) in data[..n].iter_mut().zip(scratch[..n].iter()) {
                            *dst = f32::from(*src) / 32768.0;
                        }
                        for dst in &mut data[n..] {
                            *dst = 0.0;
                        }
                    },
                    |_| {},
                    None,
                )
                .ok()
            });
            if let Some(ref st) = _stream {
                let _ = st.play();
            }
            while let Ok(pkt) = read_audio_packet(&mut aud_sock) {
                let samples: Vec<i16> = pkt
                    .payload
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| i16::from_le_bytes(*c))
                    .collect();
                if let Ok(mut g) = ring.lock() {
                    g.push_pcm(&samples);
                }
            }
        });
    }

    let mut record_file = match opts.record_path.as_deref() {
        Some(p) => {
            if !p.ends_with(".h264") && !p.ends_with(".264") {
                eprintln!(
                    "box-mirror: warning: recording writes raw Annex-B H.264 stream (even to {p})"
                );
            }
            Some(File::create(p).map_err(|e| format!("create record file {p}: {e}"))?)
        }
        None => None,
    };

    let mailbox = Arc::new(gpu::LatestFrameMailbox::new());
    let mailbox_bg = Arc::clone(&mailbox);
    let shm_path_bg = box_device_proto::shm::shm_frame_path(&serial);
    let stop_bg = Arc::clone(&stop_flag);
    let _ = vid_sock.set_read_timeout(Some(Duration::from_secs(2)));
    cleanup.video_join = Some(thread::spawn(move || {
        let Some(mut dec) = create_platform_decoder() else {
            return;
        };
        let mut last_shm_write = std::time::Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        let mut cur_sock = Some(vid_sock);
        while !stop_bg.load(Ordering::Relaxed) {
            if cur_sock.is_none() {
                thread::sleep(Duration::from_millis(250));
                if let Ok(s) = TcpStream::connect(("127.0.0.1", vid_port)) {
                    let _ = s.set_nodelay(true);
                    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                    cur_sock = Some(s);
                }
                continue;
            }
            let sock = cur_sock.as_mut().unwrap();
            match read_video_packet(sock) {
                Ok(pkt) => {
                    if let Some(ref mut f) = record_file {
                        let _ = f.write_all(&pkt.payload);
                    }
                    if pkt.is_config {
                        let _ = dec.configure(&pkt.payload);
                    } else if let Ok(Some((w, h, buf))) = dec.decode(&pkt.payload) {
                        if last_shm_write.elapsed() >= Duration::from_millis(100) {
                            let _ = box_device_proto::shm::write_shm_frame(
                                &shm_path_bg,
                                w as u32,
                                h as u32,
                                &buf,
                            );
                            last_shm_write = std::time::Instant::now();
                        }
                        mailbox_bg.publish(gpu::FrameSurface::CpuArgb {
                            width: w,
                            height: h,
                            pixels: buf,
                        });
                    }
                }
                Err(ref e)
                    if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
                {
                    continue;
                }
                Err(_) => {
                    cur_sock = None;
                }
            }
        }
    }));

    let (phys_w, phys_h) = query_wm_size(&adb, &serial);
    let title = opts
        .window_title
        .clone()
        .unwrap_or_else(|| format!("{serial} (box-mirror: Back | Home | Screen-Off | Shot)"));
    let mut window = Window::new(
        &title,
        450,
        1005,
        WindowOptions {
            resize: true,
            topmost: opts.always_on_top,
            scale_mode: minifb::ScaleMode::AspectRatioStretch,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    window.set_target_fps(opts.max_fps.unwrap_or(60).max(1));

    let mut keymap_state = match opts.keymap_path.as_deref() {
        Some(p) => {
            let src = fs::read_to_string(p).map_err(|e| format!("read keymap {p}: {e}"))?;
            let prof = keymap::KeymapProfile::parse(&src)
                .map_err(|e| format!("parse keymap {p}: {e}"))?;
            Some(keymap::KeymapState::new(prof))
        }
        None => None,
    };
    let mut prev_keymap_chars: Vec<char> = Vec::new();
    let mut pinch_active = false;
    let mut touch_active = false;
    let mut last_touch_pos = (0i32, 0i32);
    let mut pinch_start_y = 0.0f32;
    let mut pinch_span = 180i32;
    let mut is_screen_off = opts.screen_off;
    let mut was_down = false;
    let mut was_right_down = false;
    let mut was_middle_down = false;
    let mut last_gen: u64 = u64::MAX;
    let mut last_screen_off = is_screen_off;
    let mut render_buf: Vec<u32> = vec![0u32; 720 * (1560 + BAR_HEIGHT)];
    let mut cur_vid_size = (720usize, 1560usize);
    while window.is_open() {
        let cur_gen = mailbox.generation();
        if cur_gen != last_gen || is_screen_off != last_screen_off {
            let mut updated = is_screen_off != last_screen_off && !render_buf.is_empty();
            if let Some((gen_id, gpu::FrameSurface::CpuArgb { width: w, height: h, mut pixels })) =
                mailbox.take_latest()
                && pixels.len() == w * h
            {
                cur_vid_size = (w, h);
                pixels.resize(w * (h + BAR_HEIGHT), 0);
                render_buf = pixels;
                last_gen = gen_id;
                updated = true;
            }
            if updated {
                let (w, h) = cur_vid_size;
                draw_quick_bar(&mut render_buf, w, h, is_screen_off);
                let _ = window.update_with_buffer(&render_buf, w, h + BAR_HEIGHT);
                last_screen_off = is_screen_off;
            } else {
                window.update();
            }
        } else {
            window.update();
        }
        let (cur_vid_w, cur_vid_h) = cur_vid_size;
        let video_frac = cur_vid_h as f32 / (cur_vid_h + BAR_HEIGHT).max(1) as f32;
        let (eff_w, eff_h) = if cur_vid_w > cur_vid_h && phys_w < phys_h {
            (phys_h, phys_w)
        } else {
            (phys_w, phys_h)
        };

        let is_down = window.get_mouse_down(MouseButton::Left);
        let is_right_down = window.get_mouse_down(MouseButton::Right);
        let is_middle_down = window.get_mouse_down(MouseButton::Middle);
        if let Some((mx, my)) = window.get_mouse_pos(minifb::MouseMode::Clamp) {
            let (win_w, win_h) = window.get_size();
            let nx = mx / win_w.max(1) as f32;
            let ny = my / win_h.max(1) as f32;

            if quick_bar_hit_test(nx, ny, cur_vid_h + BAR_HEIGHT).is_none()
                && let Some((sx, sy)) = window.get_scroll_wheel()
                && (sx.abs() > 0.1 || sy.abs() > 0.1)
            {
                let px = (nx * eff_w).clamp(0.0, eff_w - 1.0) as i32;
                let py = ((ny / video_frac) * eff_h).clamp(0.0, eff_h - 1.0) as i32;
                let round_scroll = |v: f32| -> i32 {
                    if v.abs() <= 0.1 {
                        0
                    } else if v.abs() < 1.0 {
                        v.signum() as i32
                    } else {
                        v.round() as i32
                    }
                };
                let _ = ctrl.send_pipelined(&ControlMsg::InjectScroll {
                    x: px,
                    y: py,
                    hscroll: round_scroll(sx),
                    vscroll: round_scroll(sy),
                });
                let _ = ctrl.flush();
            }

            if let Some(action) = quick_bar_hit_test(nx, ny, cur_vid_h + BAR_HEIGHT) {
                if touch_active && !is_down {
                    touch_active = false;
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Up,
                        pointer_id: 1,
                        x: last_touch_pos.0,
                        y: last_touch_pos.1,
                    });
                    let _ = ctrl.flush();
                }
                if is_down && !was_down {
                    match action {
                        QuickAction::Back => { let _ = ctrl.inject_key(4); }
                        QuickAction::Home => { let _ = ctrl.inject_key(3); }
                        QuickAction::ToggleScreen => {
                            is_screen_off = !is_screen_off;
                            let mode = if is_screen_off {
                                DisplayPowerMode::Off
                            } else {
                                DisplayPowerMode::On
                            };
                            let _ = ctrl.set_display_power(mode);
                        }
                        QuickAction::Screenshot => {
                            let adb_bg = adb.clone();
                            let serial_bg = serial.clone();
                            thread::spawn(move || {
                                if let Ok(png) = adb_bg.exec_out(&serial_bg, "screencap -p") {
                                    let _ = fs::write("screenshot.png", png);
                                }
                            });
                        }
                    }
                }
            } else {
                let px = (nx * eff_w).clamp(0.0, eff_w - 1.0) as i32;
                let py = ((ny / video_frac) * eff_h).clamp(0.0, eff_h - 1.0) as i32;
                if is_right_down && !was_right_down {
                    if is_screen_off {
                        is_screen_off = false;
                        let _ = ctrl.set_display_power(DisplayPowerMode::On);
                    } else {
                        let _ = ctrl.inject_key(4);
                    }
                }
                if is_middle_down && !was_middle_down {
                    let _ = ctrl.inject_key(3);
                }
                let alt_drag = window.is_key_down(Key::LeftAlt)
                    || window.is_key_down(Key::RightAlt)
                    || window.is_key_down(Key::LeftCtrl)
                    || window.is_key_down(Key::RightCtrl);
                if alt_drag && is_down {
                    let cx = (eff_w * 0.5) as i32;
                    let cy = (eff_h * 0.5) as i32;
                    if !pinch_active {
                        pinch_active = true;
                        pinch_start_y = my;
                        pinch_span = 180;
                        let (p1, p2) = pinch_points(cx, cy, pinch_span, eff_w as i32, eff_h as i32);
                        let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                            action: TouchAction::Down, pointer_id: 1, x: p1.0, y: p1.1,
                        });
                        let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                            action: TouchAction::Down, pointer_id: 2, x: p2.0, y: p2.1,
                        });
                        let _ = ctrl.flush();
                    } else {
                        pinch_span = (180 + (pinch_start_y - my) as i32).clamp(30, (eff_w.min(eff_h) * 0.45) as i32);
                        let (p1, p2) = pinch_points(cx, cy, pinch_span, eff_w as i32, eff_h as i32);
                        let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                            action: TouchAction::Move, pointer_id: 1, x: p1.0, y: p1.1,
                        });
                        let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                            action: TouchAction::Move, pointer_id: 2, x: p2.0, y: p2.1,
                        });
                        let _ = ctrl.flush();
                    }
                } else if pinch_active && (!is_down || !alt_drag) {
                    pinch_active = false;
                    let cx = (eff_w * 0.5) as i32;
                    let cy = (eff_h * 0.5) as i32;
                    let (p1, p2) = pinch_points(cx, cy, pinch_span, eff_w as i32, eff_h as i32);
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Up, pointer_id: 1, x: p1.0, y: p1.1,
                    });
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Up, pointer_id: 2, x: p2.0, y: p2.1,
                    });
                    let _ = ctrl.flush();
                } else if is_down && !was_down {
                    touch_active = true;
                    last_touch_pos = (px, py);
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Down,
                        pointer_id: 1,
                        x: px,
                        y: py,
                    });
                    let _ = ctrl.flush();
                } else if is_down && was_down {
                    touch_active = true;
                    last_touch_pos = (px, py);
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Move,
                        pointer_id: 1,
                        x: px,
                        y: py,
                    });
                    let _ = ctrl.flush();
                } else if !is_down && was_down {
                    touch_active = false;
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                        action: TouchAction::Up,
                        pointer_id: 1,
                        x: px,
                        y: py,
                    });
                    let _ = ctrl.flush();
                }
            }
        }
        was_down = is_down;
        was_right_down = is_right_down;
        was_middle_down = is_middle_down;

        let cmd_held = window.is_key_down(Key::LeftSuper) || window.is_key_down(Key::RightSuper);
        let ctrl_held = window.is_key_down(Key::LeftCtrl) || window.is_key_down(Key::RightCtrl);
        let alt_held = window.is_key_down(Key::LeftAlt) || window.is_key_down(Key::RightAlt);
        let shift_held = window.is_key_down(Key::LeftShift) || window.is_key_down(Key::RightShift);

        let mut keymap_handled_keys: Vec<Key> = Vec::new();
        if let Some(ref mut km) = keymap_state {
            if alt_held && window.is_key_pressed(Key::R, KeyRepeat::No)
                && let Some(ref p) = opts.keymap_path
                && let Ok(src) = fs::read_to_string(p)
                && let Ok(prof) = keymap::KeymapProfile::parse(&src)
            {
                for m in km.release_all() {
                    let _ = ctrl.send_pipelined(&m);
                }
                *km = keymap::KeymapState::new(prof);
                let _ = ctrl.flush();
            }
            let cur_pairs: Vec<(Key, char)> = window
                .get_keys()
                .into_iter()
                .filter_map(|k| minifb_key_char(k).map(|c| (k, c)))
                .collect();
            let cur_chars: Vec<char> = cur_pairs.iter().map(|(_, c)| *c).collect();
            for &(k, ch) in &cur_pairs {
                if !prev_keymap_chars.contains(&ch) {
                    if km.profile.toggle_key == ch {
                        for m in km.toggle() {
                            let _ = ctrl.send_pipelined(&m);
                        }
                        keymap_handled_keys.push(k);
                    } else {
                        let msgs = km.on_key(ch, true, eff_w, eff_h);
                        if !msgs.is_empty() {
                            keymap_handled_keys.push(k);
                        }
                        for m in msgs {
                            let _ = ctrl.send_pipelined(&m);
                        }
                    }
                } else if km.enabled {
                    keymap_handled_keys.push(k);
                }
            }
            for &ch in &prev_keymap_chars {
                if !cur_chars.contains(&ch) {
                    for m in km.on_key(ch, false, eff_w, eff_h) {
                        let _ = ctrl.send_pipelined(&m);
                    }
                }
            }
            let _ = ctrl.flush();
            prev_keymap_chars = cur_chars;
        }

        let repeat = if should_repeat_key(alt_held, cmd_held || ctrl_held, shift_held) {
            KeyRepeat::Yes
        } else {
            KeyRepeat::No
        };
        let mut close_requested = false;
        for k in window.get_keys_pressed(repeat) {
            if keymap_handled_keys.contains(&k) {
                continue;
            }
            if is_window_close_shortcut_os(alt_held, cmd_held, k) {
                close_requested = true;
                break;
            }
            let copy_mod = if cfg!(target_os = "macos") { cmd_held } else { ctrl_held };
            // Clipboard paste: Cmd+V (macOS) / Ctrl+V (Win/Linux) or Alt/Option+V
            if (copy_mod || alt_held) && k == Key::V {
                if let Some(text) = host_clipboard_get() {
                    let _ = ctrl.set_clipboard(&text, true);
                }
                continue;
            }
            // Clipboard copy/cut -> wait briefly so Android updates ClipboardManager before reading
            if copy_mod && (k == Key::C || k == Key::X) {
                let keycode = if k == Key::C { 31 } else { 52 };
                let _ = ctrl.send_pipelined(&ControlMsg::InjectKeyMeta {
                    keycode,
                    metastate: META_CTRL_ON,
                });
                let _ = ctrl.flush();
                thread::sleep(Duration::from_millis(120));
                if let Ok(text) = ctrl.get_clipboard()
                    && !text.is_empty()
                {
                    host_clipboard_set(&text);
                }
                continue;
            }
            // Option (Alt) = scrcpy device control shortcuts (never conflicts with Cmd+S/B/P/O/H/N in apps)
            if alt_held {
                if k == Key::Up {
                    let _ = ctrl.inject_key(24);
                    continue;
                }
                if k == Key::Down {
                    let _ = ctrl.inject_key(25);
                    continue;
                }
                let sc = match k {
                    Key::O => match_shortcut(true, shift_held, 'o'),
                    Key::H => match_shortcut(true, shift_held, 'h'),
                    Key::B => match_shortcut(true, shift_held, 'b'),
                    Key::S => match_shortcut(true, shift_held, 's'),
                    Key::P => match_shortcut(true, shift_held, 'p'),
                    Key::N => match_shortcut(true, shift_held, 'n'),
                    _ => None,
                };
                if let Some(act) = sc {
                    match act {
                        ShortcutAction::ScreenOff => {
                            is_screen_off = true;
                            let _ = ctrl.set_display_power(DisplayPowerMode::Off);
                        }
                        ShortcutAction::ScreenOn => {
                            is_screen_off = false;
                            let _ = ctrl.set_display_power(DisplayPowerMode::On);
                        }
                        ShortcutAction::Home => { let _ = ctrl.inject_key(3); }
                        ShortcutAction::Back => { let _ = ctrl.inject_key(4); }
                        ShortcutAction::AppSwitch => { let _ = ctrl.inject_key(187); }
                        ShortcutAction::Power => { let _ = ctrl.inject_key(26); }
                        ShortcutAction::ExpandNotifications => {
                            let adb_bg = adb.clone();
                            let serial_bg = serial.clone();
                            thread::spawn(move || {
                                let _ = adb_bg.shell(&serial_bg, "cmd statusbar expand-notifications");
                            });
                        }
                        ShortcutAction::CollapseNotifications => {
                            let adb_bg = adb.clone();
                            let serial_bg = serial.clone();
                            thread::spawn(move || {
                                let _ = adb_bg.shell(&serial_bg, "cmd statusbar collapse");
                            });
                        }
                    }
                    continue;
                }
            }

            if let Some(code) = map_minifb_key(k) {
                let meta = compute_key_metastate(cmd_held || ctrl_held, shift_held);
                if meta != 0 {
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectKeyMeta {
                        keycode: code,
                        metastate: meta,
                    });
                } else {
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectKeyFast { keycode: code });
                }
                let _ = ctrl.flush();
            }
        }
        if close_requested {
            break;
        }
    }

    if let Some(ref mut km) = keymap_state {
        for m in km.release_all() {
            let _ = ctrl.send_pipelined(&m);
        }
        let _ = ctrl.flush();
    }
    if is_screen_off {
        let _ = ctrl.set_display_power(DisplayPowerMode::On);
    }
    let _ = ctrl.shutdown();
    drop(cleanup);
    Ok(())
}

fn minifb_key_char(k: minifb::Key) -> Option<char> {
    use minifb::Key;
    Some(match k {
        Key::A => 'a', Key::B => 'b', Key::C => 'c', Key::D => 'd', Key::E => 'e',
        Key::F => 'f', Key::G => 'g', Key::H => 'h', Key::I => 'i', Key::J => 'j',
        Key::K => 'k', Key::L => 'l', Key::M => 'm', Key::N => 'n', Key::O => 'o',
        Key::P => 'p', Key::Q => 'q', Key::R => 'r', Key::S => 's', Key::T => 't',
        Key::U => 'u', Key::V => 'v', Key::W => 'w', Key::X => 'x', Key::Y => 'y',
        Key::Z => 'z',
        Key::Key0 => '0', Key::Key1 => '1', Key::Key2 => '2', Key::Key3 => '3', Key::Key4 => '4',
        Key::Key5 => '5', Key::Key6 => '6', Key::Key7 => '7', Key::Key8 => '8', Key::Key9 => '9',
        Key::Space => ' ',
        Key::Backquote => '`',
        Key::Tab => '\t',
        _ => return None,
    })
}

pub fn run_with_prog(prog: &str, args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h")
        || args.first().map(String::as_str) == Some("help")
    {
        println!(
            "Usage: {prog} [-s|--serial SERIAL_OR_ALIAS] [-d|--select-usb] [-e|--select-tcpip] [-S|--turn-screen-off|--screen-off] [-w|--stay-awake] [-t|--show-touches] [--always-on-top] [--window-title TITLE] [--no-audio|--no-audio-playback] [-m|--max-size SIZE] [--max-fps FPS] [-r|--record PATH] [--keymap PATH] [SERIAL_OR_ALIAS]"
        );
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-v" || arg == "-V")
        || args.first().map(String::as_str) == Some("version")
    {
        println!("{prog} {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    run_gui(parse_args_from(args)?)
}

pub fn run(args: &[String]) -> Result<(), String> {
    run_with_prog("box-adb mirror", args)
}

pub fn run_legacy() {
    if let Err(error) = run_with_prog("box-mirror", &env::args().skip(1).collect::<Vec<_>>()) {
        eprintln!("Error: {error}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t11_01_cli_parses_keymap_and_no_audio_flags() {
        let args = vec![
            "--serial".to_owned(),
            "08101FDD4000BP".to_owned(),
            "--keymap".to_owned(),
            "wasd.conf".to_owned(),
            "--no-audio".to_owned(),
            "--screen-off".to_owned(),
        ];
        let parsed = parse_args_from(&args).unwrap();
        assert_eq!(parsed.serial.as_deref(), Some("08101FDD4000BP"));
        assert_eq!(parsed.keymap_path.as_deref(), Some("wasd.conf"));
        assert!(parsed.no_audio);
        assert!(parsed.screen_off);

        let scrcpy_style = vec![
            "-Sw".to_owned(),
            "-m".to_owned(),
            "1024".to_owned(),
            "-r".to_owned(),
            "out.h264".to_owned(),
            "pixel5".to_owned(),
        ];
        let p2 = parse_args_from(&scrcpy_style).unwrap();
        assert!(p2.screen_off && p2.stay_awake);
        assert_eq!(p2.max_size, 1024);
        assert_eq!(p2.record_path.as_deref(), Some("out.h264"));
        assert_eq!(p2.serial.as_deref(), Some("pixel5"));
    }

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

        let no_audio_pb = vec!["--no-audio-playback".to_owned()];
        assert!(
            parse_args_from(&no_audio_pb).unwrap().no_audio,
            "--no-audio-playback should disable audio playback"
        );

        let no_playback = vec!["--no-playback".to_owned()];
        assert!(
            !parse_args_from(&no_playback).unwrap().no_audio,
            "--no-playback must not be conflated with --no-audio"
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
    fn quick_bar_hit_test_zones() {
        assert_eq!(quick_bar_hit_test(0.5, 0.5, 1608), None);
        assert_eq!(quick_bar_hit_test(0.10, 0.99, 1608), Some(QuickAction::Back));
        assert_eq!(quick_bar_hit_test(0.35, 0.99, 1608), Some(QuickAction::Home));
        assert_eq!(quick_bar_hit_test(0.60, 0.99, 1608), Some(QuickAction::ToggleScreen));
        assert_eq!(quick_bar_hit_test(0.90, 0.99, 1608), Some(QuickAction::Screenshot));
    }

    #[test]
    fn t6_02_shortcut_dispatcher_mapping() {
        assert_eq!(match_shortcut(false, false, 'o'), None);
        assert_eq!(match_shortcut(true, false, 'o'), Some(ShortcutAction::ScreenOff));
        assert_eq!(match_shortcut(true, true, 'o'), Some(ShortcutAction::ScreenOn));
        assert_eq!(match_shortcut(true, false, 'h'), Some(ShortcutAction::Home));
        assert_eq!(match_shortcut(true, false, 'b'), Some(ShortcutAction::Back));
        assert_eq!(match_shortcut(true, false, 's'), Some(ShortcutAction::AppSwitch));
        assert_eq!(match_shortcut(true, false, 'n'), Some(ShortcutAction::ExpandNotifications));
    }

    #[test]
    fn t7_02_clipboard_loop_guard() {
        let mut guard = ClipboardLoopGuard::default();
        assert!(guard.should_apply(1, "hello"));
        assert!(!guard.should_apply(1, "hello"));
        assert!(guard.should_apply(2, "hello"));
    }

    #[test]
    fn t9_03_audio_ring_buffer_underrun_and_overflow() {
        let mut rb = AudioRingBuffer::new(4);
        let mut out = [99i16; 3];
        rb.pop_into(&mut out);
        assert_eq!(out, [0, 0, 0]);

        rb.push_pcm(&[1, 2, 3, 4, 5, 6]);
        let mut got = [0i16; 4];
        rb.pop_into(&mut got);
        assert_eq!(got, [3, 4, 5, 6]);
    }

    #[test]
    fn audio_ring_buffer_preserves_fifo_when_wrapped() {
        let mut ring = AudioRingBuffer::new(5);
        ring.push_pcm(&[1, 2, 3, 4]);
        let mut first = [0; 3];
        ring.pop_into(&mut first);
        assert_eq!(first, [1, 2, 3]);

        ring.push_pcm(&[5, 6, 7, 8, 9]);
        let mut rest = [-1; 6];
        ring.pop_into(&mut rest);
        assert_eq!(rest, [5, 6, 7, 8, 9, 0]);

        let mut disabled = AudioRingBuffer::new(0);
        disabled.push_pcm(&[42]);
        disabled.pop_into(&mut rest);
        assert_eq!(rest, [0; 6]);
    }

    #[test]
    fn t9_07_pinch_points_clamped_to_screen() {
        let (p1, p2) = pinch_points(540, 1170, 200, 1080, 2340);
        assert_eq!(p1, (340, 970));
        assert_eq!(p2, (740, 1370));

        let (c1, c2) = pinch_points(50, 50, 200, 1080, 2340);
        assert_eq!(c1, (0, 0));
        assert_eq!(c2, (250, 250));
    }

    #[test]
    fn t10_01_keymapper_wasd_diagonal_and_toggle_release() {
        let cfg = "\
toggle=`
dpad=w,s,a,d,0.2,0.75,0.10
tap=space,0.85,0.80
";
        let profile = keymap::KeymapProfile::parse(cfg).unwrap();
        let mut state = keymap::KeymapState::new(profile);

        // W + D diagonal -> normalized 1/sqrt(2) on pointer_id=2
        let m1 = state.on_key('w', true, 1000.0, 2000.0);
        assert_eq!(m1.len(), 2); // Down(center) + Move(up)
        let m2 = state.on_key('d', true, 1000.0, 2000.0);
        assert_eq!(m2.len(), 1); // Move(up-right)
        if let ControlMsg::InjectTouchFast { pointer_id, x, y, .. } = m2[0] {
            assert_eq!(pointer_id, 2);
            // 0.2 + 0.1 / sqrt(2) = 0.2707 -> ~270
            assert!((268..=273).contains(&x));
            assert!(y < 1500);
        } else {
            panic!("expected InjectTouchFast");
        }

        // Simultaneous Space tap on independent pointer_id=10
        let m3 = state.on_key(' ', true, 1000.0, 2000.0);
        assert!(matches!(m3[0], ControlMsg::InjectTouchFast { pointer_id: 10, action: TouchAction::Down, .. }));

        // Toggle off -> must release BOTH pointer_id 10 and pointer_id 2 cleanly
        let rel = state.toggle();
        assert_eq!(rel.len(), 2);
        assert!(rel.iter().all(|m| matches!(m, ControlMsg::InjectTouchFast { action: TouchAction::Up, .. })));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn t4_02_videotoolbox_configures_sps_pps_cleanly() {
        use super::vt::VideoDecoder;

        let sps_pps: &[u8] = &[
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x0D, 0xD9, 0x01, 0x41, 0xFB, 0x01, 0x10,
            0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0x20, 0xF1, 0x42, 0xA4, 0x80,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCB, 0x83, 0xCB, 0x20,
        ];
        let mut dec = VideoDecoder::new().expect("VideoToolbox decoder allocation");
        dec.configure(sps_pps).expect("SPS/PPS configuration must succeed");
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn t4_03_live_server_ping_and_first_video_frame_on_pixel5() {
        use super::vt::VideoDecoder;

        let adb = AdbClient::connect_default().unwrap();
        let serial = "08101FDD4000BP";
        push_if_needed(
            &adb,
            serial,
            Path::new("../../target/android-shim/classes.dex"),
            "/data/local/tmp/classes.dex",
            0o644,
        )
        .unwrap();
        push_if_needed(
            &adb,
            serial,
            Path::new("../../target/aarch64-linux-android/release/libbox_device_agent.so"),
            "/data/local/tmp/libbox_device_agent.so",
            0o755,
        )
        .unwrap();

        let _ = adb.kill_forward(serial, "tcp:27193");
        let _ = adb.kill_forward(serial, "tcp:27194");
        adb.forward(serial, "tcp:27193", "localabstract:pixel5_e2e_ctrl")
            .unwrap();
        adb.forward(serial, "tcp:27194", "localabstract:pixel5_e2e_vid")
            .unwrap();

        let adb_bg = adb.clone();
        thread::spawn(move || {
            let _ = adb_bg.shell(
                "08101FDD4000BP",
                "CLASSPATH=/data/local/tmp/classes.dex app_process / com.bizbox.boxagent.Server /data/local/tmp/libbox_device_agent.so pixel5_e2e_ctrl pixel5_e2e_vid '' 1280",
            );
        });

        let mut ctrl = None;
        for _ in 0..40 {
            if let Ok(mut c) = RemoteClient::connect("127.0.0.1:27193")
                && c.ping(42).ok() == Some(42)
            {
                ctrl = Some(c);
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
        let mut ctrl = ctrl.expect("device-server control socket should accept and pong");

        let mut vid_sock = None;
        for _ in 0..40 {
            if let Ok(s) = TcpStream::connect("127.0.0.1:27194") {
                let _ = s.set_nodelay(true);
                vid_sock = Some(s);
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let mut vid_sock = vid_sock.expect("device-server video socket should accept");

        let mut dec = VideoDecoder::new().unwrap();
        let mut configured = false;
        let mut decoded_frame = None;
        for _ in 0..30 {
            let pkt = read_video_packet(&mut vid_sock).unwrap();
            if pkt.is_config {
                dec.configure(&pkt.payload).unwrap();
                configured = true;
            } else if configured
                && let Some((w, h, buf)) = dec.decode(&pkt.payload).unwrap()
            {
                decoded_frame = Some((w, h, buf.len()));
                break;
            }
        }
        assert!(configured, "expected SPS/PPS config packet from Pixel 5");
        let (w, h, len) = decoded_frame.expect("expected decoded VideoToolbox frame from Pixel 5");
        assert!(w > 0 && h > 0 && len == w * h);

        let _ = ctrl.shutdown();
        let _ = adb.kill_forward(serial, "tcp:27193");
        let _ = adb.kill_forward(serial, "tcp:27194");
    }

    struct ChunkedReader<'a> {
        data: &'a [u8],
        pos: usize,
        max_chunk: usize,
        reads_after_21: usize,
    }

    impl<'a> Read for ChunkedReader<'a> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let n = buf.len().min(self.max_chunk).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            if self.pos > 21 {
                self.reads_after_21 += 1;
            }
            Ok(n)
        }
    }

    #[test]
    fn t13_05_read_video_and_audio_packets_short_reads_and_empty_payload() {
        let v1 = VideoPacket {
            width: 584,
            height: 1280,
            pts_us: 1001,
            is_config: true,
            is_keyframe: false,
            payload: vec![],
        };
        let v2 = VideoPacket {
            width: 584,
            height: 1280,
            pts_us: 2002,
            is_config: false,
            is_keyframe: true,
            payload: vec![0, 0, 0, 1, 0x65, 0x88, 0x84],
        };
        let mut v_stream = v1.encode().unwrap();
        v_stream.extend_from_slice(&v2.encode().unwrap());
        let mut vr = ChunkedReader {
            data: &v_stream,
            pos: 0,
            max_chunk: 5,
            reads_after_21: 0,
        };
        assert_eq!(read_video_packet(&mut vr).unwrap(), v1);
        assert_eq!(vr.pos, 21);
        assert_eq!(read_video_packet(&mut vr).unwrap(), v2);
        assert_eq!(vr.pos, v_stream.len());

        let a1 = AudioPacket {
            sample_rate: 48_000,
            channels: 2,
            pts_us: 3003,
            payload: vec![],
        };
        let a2 = AudioPacket {
            sample_rate: 48_000,
            channels: 2,
            pts_us: 4004,
            payload: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        let mut a_stream = a1.encode().unwrap();
        a_stream.extend_from_slice(&a2.encode().unwrap());
        let mut ar = ChunkedReader {
            data: &a_stream,
            pos: 0,
            max_chunk: 7,
            reads_after_21: 0,
        };
        assert_eq!(read_audio_packet(&mut ar).unwrap(), a1);
        assert_eq!(ar.pos, 21);
        assert_eq!(read_audio_packet(&mut ar).unwrap(), a2);
        assert_eq!(ar.pos, a_stream.len());
    }

    #[test]
    fn t13_06_rejects_bad_magic_oversized_and_truncated_before_payload_read() {
        // Max valid length accepted by header validator
        let mut max_hdr = [0u8; 21];
        max_hdr[0..4].copy_from_slice(&box_device_proto::VIDEO_MAGIC);
        max_hdr[17..21].copy_from_slice(&(box_device_proto::MAX_FRAME_SIZE as u32).to_be_bytes());
        assert_eq!(
            VideoPacket::decode_header(&max_hdr).unwrap().5,
            box_device_proto::MAX_FRAME_SIZE
        );

        // Oversized rejected before payload read
        let mut over = max_hdr;
        over[17..21].copy_from_slice(&((box_device_proto::MAX_FRAME_SIZE as u32) + 1).to_be_bytes());
        let mut buf = over.to_vec();
        buf.extend_from_slice(&[0xAA; 64]);
        let mut r = ChunkedReader {
            data: &buf,
            pos: 0,
            max_chunk: 21,
            reads_after_21: 0,
        };
        assert_eq!(
            read_video_packet(&mut r).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(r.reads_after_21, 0);

        // Bad magic rejected before payload read
        let mut bad_magic = buf.clone();
        bad_magic[0..4].copy_from_slice(b"NOPE");
        let mut r2 = ChunkedReader {
            data: &bad_magic,
            pos: 0,
            max_chunk: 21,
            reads_after_21: 0,
        };
        assert_eq!(
            read_audio_packet(&mut r2).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(r2.reads_after_21, 0);

        // Short header -> UnexpectedEof
        let mut r3 = ChunkedReader {
            data: &max_hdr[..10],
            pos: 0,
            max_chunk: 10,
            reads_after_21: 0,
        };
        assert_eq!(
            read_video_packet(&mut r3).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );

        // Short payload -> UnexpectedEof
        let mut short_payload = AudioPacket {
            sample_rate: 48_000,
            channels: 2,
            pts_us: 1,
            payload: vec![1, 2, 3, 4, 5, 6],
        }
        .encode()
        .unwrap();
        short_payload.truncate(23);
        let mut r4 = ChunkedReader {
            data: &short_payload,
            pos: 0,
            max_chunk: 32,
            reads_after_21: 0,
        };
        assert_eq!(
            read_audio_packet(&mut r4).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    #[ignore]
    fn t13_07_direct_packet_read_benchmark() {
        use std::io::Cursor;
        use std::time::Instant;

        let bench_case = |label: &str, encoded: &[u8], payload_len: usize, is_audio: bool| {
            // Warmup
            for _ in 0..3 {
                let mut cur = Cursor::new(encoded);
                if is_audio {
                    let _ = read_audio_packet(&mut cur).unwrap();
                } else {
                    let _ = read_video_packet(&mut cur).unwrap();
                }
            }
            let mut samples_ns = Vec::with_capacity(15);
            for _ in 0..15 {
                let t0 = Instant::now();
                let mut cur = Cursor::new(encoded);
                if is_audio {
                    let _ = read_audio_packet(&mut cur).unwrap();
                } else {
                    let _ = read_video_packet(&mut cur).unwrap();
                }
                samples_ns.push(t0.elapsed().as_nanos() as f64);
            }
            samples_ns.sort_by(|a, b| a.total_cmp(b));
            let p50 = samples_ns[7];
            let p90 = samples_ns[13];
            let mib_s = (payload_len as f64 / (1024.0 * 1024.0)) / (p50 / 1e9);
            println!("{label}: p50={p50:.0} ns/pkt, p90={p90:.0} ns/pkt, throughput={mib_s:.1} MiB/s");
        };

        let pcm = AudioPacket {
            sample_rate: 48_000,
            channels: 2,
            pts_us: 1,
            payload: vec![0x55; 2048],
        }
        .encode()
        .unwrap();
        bench_case("P5AU 2KiB", &pcm, 2048, true);

        let v32 = VideoPacket {
            width: 584,
            height: 1280,
            pts_us: 2,
            is_config: false,
            is_keyframe: false,
            payload: vec![0x77; 32 * 1024],
        }
        .encode()
        .unwrap();
        bench_case("P5VD 32KiB", &v32, 32 * 1024, false);

        let v256 = VideoPacket {
            width: 584,
            height: 1280,
            pts_us: 3,
            is_config: false,
            is_keyframe: true,
            payload: vec![0x99; 256 * 1024],
        }
        .encode()
        .unwrap();
        bench_case("P5VD 256KiB", &v256, 256 * 1024, false);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn t13_08_annexb_to_avcc_mixed_start_codes_and_many_small_nals() {
        // Fixture with 4-byte start code, 3-byte start code, and >80 tiny 3-byte NALs
        // (would have overflowed the old `len + 64` allocation).
        let mut annexb = Vec::new();
        annexb.extend_from_slice(&[0, 0, 0, 1, 0x09, 0x10]); // 2-byte AUD
        annexb.extend_from_slice(&[0, 0, 1, 0x06, 0x05, 0xFF]); // 3-byte SEI
        for i in 1..=80u8 {
            annexb.extend_from_slice(&[0, 0, 1, 0x01, i]); // 2-byte slice NAL with 3-byte prefix
        }

        let mut expected = Vec::new();
        expected.extend_from_slice(&2u32.to_be_bytes());
        expected.extend_from_slice(&[0x09, 0x10]);
        expected.extend_from_slice(&3u32.to_be_bytes());
        expected.extend_from_slice(&[0x06, 0x05, 0xFF]);
        for i in 1..=80u8 {
            expected.extend_from_slice(&2u32.to_be_bytes());
            expected.extend_from_slice(&[0x01, i]);
        }

        let mut calc_len = 0usize;
        let rc_sz = unsafe { super::vt::vt_annexb_avcc_size(annexb.as_ptr(), annexb.len(), &mut calc_len) };
        assert_eq!(rc_sz, 0);
        assert_eq!(calc_len, expected.len());

        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len = 0usize;
        let rc = unsafe {
            super::vt::vt_annexb_to_avcc(annexb.as_ptr(), annexb.len(), &mut out_ptr, &mut out_len)
        };
        assert_eq!(rc, 0);
        assert!(!out_ptr.is_null());
        assert_eq!(out_len, calc_len);
        let got = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
        unsafe { super::vt::vt_avcc_free(out_ptr) };
        assert_eq!(got, expected);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn t13_09_and_t13_10_avcc_empty_boundary_and_recovery() {
        let mut calc_len = 123usize;
        let rc_empty = unsafe { super::vt::vt_annexb_avcc_size(std::ptr::null(), 0, &mut calc_len) };
        assert_eq!(rc_empty, -3);
        assert_eq!(calc_len, 0);

        let no_sc = [0x11u8, 0x22, 0x33, 0x44];
        assert_eq!(
            unsafe { super::vt::vt_annexb_avcc_size(no_sc.as_ptr(), no_sc.len(), &mut calc_len) },
            -3
        );

        let mut dec = super::vt::VideoDecoder::new().expect("VideoDecoder");
        // Valid 64x64 baseline SPS/PPS + IDR slice (or configure + empty input recovery check)
        let sps_pps = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x0D, 0xD9, 0x01, 0x41, 0xFB, 0x01, 0x10,
            0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0x20, 0xF1, 0x42, 0xA4, 0x80,
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCB, 0x83, 0xCB, 0x20,
        ];
        dec.configure(&sps_pps).expect("configure SPS/PPS");
        assert_eq!(dec.decode(&[]), Err(-3));
        // Decoder remains usable after empty input error
        assert_eq!(dec.decode(&no_sc), Err(-3));
    }
}
