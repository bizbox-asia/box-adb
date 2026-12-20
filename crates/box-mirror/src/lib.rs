//! Native macOS GUI mirror (`box-mirror`) using Apple VideoToolbox + minifb + box-adb.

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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
}

const BAR_HEIGHT: usize = 48;
const META_CTRL_ON: i32 = 0x1000;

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
    ExpandNotifications,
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

fn match_shortcut(alt_held: bool, shift_held: bool, key_code: char) -> Option<ShortcutAction> {
    if !alt_held {
        return None;
    }
    match (key_code, shift_held) {
        ('o', false) => Some(ShortcutAction::ScreenOff),
        ('o', true) => Some(ShortcutAction::ScreenOn),
        ('h', _) => Some(ShortcutAction::Home),
        ('b', _) => Some(ShortcutAction::Back),
        ('s', _) => Some(ShortcutAction::AppSwitch),
        ('n', _) => Some(ShortcutAction::ExpandNotifications),
        _ => None,
    }
}

#[allow(dead_code)]
#[derive(Default)]
struct ClipboardLoopGuard {
    last_seq: u64,
    last_text: String,
}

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

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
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
        Key::Up => Some(19),
        Key::Down => Some(20),
        Key::Left => Some(21),
        Key::Right => Some(22),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
struct MirrorArgs {
    serial: Option<String>,
    screen_off: bool,
    stay_awake: bool,
    no_audio: bool,
    max_size: u16,
    record_path: Option<String>,
    keymap_path: Option<String>,
}

#[cfg(target_os = "macos")]
fn parse_args_from(args: &[String]) -> MirrorArgs {
    let mut out = MirrorArgs {
        serial: None,
        screen_off: false,
        stay_awake: false,
        no_audio: false,
        max_size: 1280,
        record_path: None,
        keymap_path: None,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--screen-off" => out.screen_off = true,
            "--stay-awake" => out.stay_awake = true,
            "--no-audio" => out.no_audio = true,
            "--serial" | "-s" if i + 1 < args.len() => {
                out.serial = Some(args[i + 1].clone());
                i += 1;
            }
            "--max-size" if i + 1 < args.len() => {
                out.max_size = args[i + 1].parse().unwrap_or(1280);
                i += 1;
            }
            "--record" if i + 1 < args.len() => {
                out.record_path = Some(args[i + 1].clone());
                i += 1;
            }
            "--keymap" if i + 1 < args.len() => {
                out.keymap_path = Some(args[i + 1].clone());
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

#[cfg(target_os = "macos")]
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
        adb.acquire_forward(&serial, Some(27185), "localabstract:pixel5_remote_aud").ok()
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

#[cfg(target_os = "macos")]
fn run_gui(opts: MirrorArgs) -> Result<(), String> {
    use minifb::{Key, KeyRepeat, MouseButton, Window, WindowOptions};

    let adb = AdbClient::connect_default().map_err(|e| e.to_string())?;
    let aliases = load_aliases_checked(&default_alias_path()).map_err(|e| e.to_string())?;
    let devices = adb.list_devices().map_err(|e| e.to_string())?;
    let serial = resolve_target(&devices, &aliases, opts.serial.as_deref()).map_err(|e| e.to_string())?;

    let prev_stay_awake = if opts.stay_awake {
        let prev = adb.shell(&serial, "settings get global stay_on_while_plugged_in").ok();
        let _ = adb.shell(&serial, "settings put global stay_on_while_plugged_in 7");
        prev
    } else {
        None
    };

    let embedded = box_device_client::agent::embedded()
        .map(|agent| agent.start_mirror(&adb, &serial, !opts.no_audio, u32::from(opts.max_size)))
        .transpose()?;
    let legacy = if embedded.is_none() { Some(start_legacy(&adb, &serial, &opts)?) } else { None };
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
                    .chunks_exact(2)
                    .map(|c| i16::from_le_bytes([c[0], c[1]]))
                    .collect();
                if let Ok(mut g) = ring.lock() {
                    g.push_pcm(&samples);
                }
            }
        });
    }

    let mut record_file = opts
        .record_path
        .as_deref()
        .and_then(|p| File::create(p).ok());

    let shared_frame: Arc<Mutex<(usize, usize, Vec<u32>)>> = Arc::new(Mutex::new((720, 1560, vec![0u32; 720 * 1560])));
    let shared_bg = Arc::clone(&shared_frame);
    let frame_gen = Arc::new(AtomicU64::new(0));
    let frame_gen_bg = Arc::clone(&frame_gen);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop_flag);
    let _ = vid_sock.set_read_timeout(Some(Duration::from_secs(2)));
    thread::spawn(move || {
        let Some(mut dec) = vt::VideoDecoder::new() else {
            return;
        };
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
                    } else if let Ok(Some((w, h, buf))) = dec.decode(&pkt.payload)
                        && let Ok(mut guard) = shared_bg.lock()
                    {
                        *guard = (w, h, buf);
                        frame_gen_bg.fetch_add(1, Ordering::Release);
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
    });

    let (phys_w, phys_h) = query_wm_size(&adb, &serial);
    let mut window = Window::new(
        &format!("{serial} (box-mirror: Back | Home | Screen-Off | Shot)"),
        450,
        1005,
        WindowOptions {
            resize: true,
            scale_mode: minifb::ScaleMode::AspectRatioStretch,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    window.set_target_fps(60);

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
    let mut is_screen_off = opts.screen_off;
    let mut was_down = false;
    let mut last_gen: u64 = u64::MAX;
    let mut last_screen_off = is_screen_off;
    let mut render_buf: Vec<u32> = Vec::new();
    let mut cur_vid_size = (720usize, 1560usize);
    while window.is_open() && !window.is_key_down(Key::Escape) {
        let cur_gen = frame_gen.load(Ordering::Acquire);
        if cur_gen != last_gen || is_screen_off != last_screen_off {
            let copied = if let Ok(guard) = shared_frame.lock() {
                let (w, h, ref buf) = *guard;
                if buf.len() == w * h {
                    cur_vid_size = (w, h);
                    render_buf.resize(w * (h + BAR_HEIGHT), 0);
                    render_buf[..w * h].copy_from_slice(buf);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if copied {
                let (w, h) = cur_vid_size;
                draw_quick_bar(&mut render_buf, w, h, is_screen_off);
                let _ = window.update_with_buffer(&render_buf, w, h + BAR_HEIGHT);
                last_gen = cur_gen;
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
        if let Some((mx, my)) = window.get_mouse_pos(minifb::MouseMode::Clamp) {
            let (win_w, win_h) = window.get_size();
            let nx = mx / win_w.max(1) as f32;
            let ny = my / win_h.max(1) as f32;

            if let Some((sx, sy)) = window.get_scroll_wheel()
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
                            if let Ok(png) = adb.exec_out(&serial, "screencap -p") {
                                let _ = fs::write("screenshot.png", png);
                            }
                        }
                    }
                }
            } else {
                let px = (nx * eff_w).clamp(0.0, eff_w - 1.0) as i32;
                let py = ((ny / video_frac) * eff_h).clamp(0.0, eff_h - 1.0) as i32;
                let alt_drag = window.is_key_down(Key::LeftAlt) || window.is_key_down(Key::RightAlt);
                if alt_drag && is_down {
                    let cx = (eff_w * 0.5) as i32;
                    let cy = (eff_h * 0.5) as i32;
                    if !pinch_active {
                        pinch_active = true;
                        pinch_start_y = my;
                        let (p1, p2) = pinch_points(cx, cy, 180, eff_w as i32, eff_h as i32);
                        let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                            action: TouchAction::Down, pointer_id: 1, x: p1.0, y: p1.1,
                        });
                        let _ = ctrl.send_pipelined(&ControlMsg::InjectTouchFast {
                            action: TouchAction::Down, pointer_id: 2, x: p2.0, y: p2.1,
                        });
                        let _ = ctrl.flush();
                    } else {
                        let span = (180 + (pinch_start_y - my) as i32).clamp(30, (eff_w.min(eff_h) * 0.45) as i32);
                        let (p1, p2) = pinch_points(cx, cy, span, eff_w as i32, eff_h as i32);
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
                    let (p1, p2) = pinch_points(cx, cy, 180, eff_w as i32, eff_h as i32);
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

        let cmd_held = window.is_key_down(Key::LeftSuper) || window.is_key_down(Key::RightSuper);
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

        for k in window.get_keys_pressed(KeyRepeat::No) {
            if keymap_handled_keys.contains(&k) {
                continue;
            }
            if alt_held {
                let sc = match k {
                    Key::O => match_shortcut(true, shift_held, 'o'),
                    Key::H => match_shortcut(true, shift_held, 'h'),
                    Key::B => match_shortcut(true, shift_held, 'b'),
                    Key::S => match_shortcut(true, shift_held, 's'),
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
                        ShortcutAction::ExpandNotifications => {
                            let _ = adb.shell(&serial, "cmd statusbar expand-notifications");
                        }
                    }
                    continue;
                }
            }

            if cmd_held && k == Key::V {
                if let Ok(out) = process::Command::new("pbpaste").output()
                    && let Ok(text) = String::from_utf8(out.stdout)
                {
                    let _ = ctrl.set_clipboard(&text, true);
                }
                continue;
            }
            if let Some(code) = map_minifb_key(k) {
                if cmd_held {
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectKeyMeta {
                        keycode: code,
                        metastate: META_CTRL_ON,
                    });
                } else {
                    let _ = ctrl.send_pipelined(&ControlMsg::InjectKeyFast { keycode: code });
                }
                let _ = ctrl.flush();
            }
        }
    }

    if let Some(ref mut km) = keymap_state {
        for m in km.release_all() {
            let _ = ctrl.send_pipelined(&m);
        }
        let _ = ctrl.flush();
    }
    if opts.screen_off {
        let _ = ctrl.set_display_power(DisplayPowerMode::On);
    }
    if let Some(prev) = prev_stay_awake {
        let val = prev.trim();
        if !val.is_empty() && val.chars().all(|c| c.is_ascii_digit()) {
            let _ = adb.shell(&serial, &format!("settings put global stay_on_while_plugged_in {val}"));
        } else {
            let _ = adb.shell(&serial, "settings put global stay_on_while_plugged_in 0");
        }
    }
    stop_flag.store(true, Ordering::Relaxed);
    let _ = ctrl.shutdown();
    if legacy.is_some() {
        let _ = adb.shell(&serial, "pkill -f '[c]om.bizbox.boxagent.Server' || true");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
pub fn run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("Usage: box-adb mirror [--serial SERIAL] [--screen-off] [--stay-awake] [--no-audio] [--max-size SIZE] [--record PATH] [--keymap PATH]");
        return Ok(());
    }
    run_gui(parse_args_from(args))
}

pub fn run_legacy() {
    #[cfg(target_os = "macos")]
    if let Err(error) = run(&env::args().skip(1).collect::<Vec<_>>()) {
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
        let parsed = parse_args_from(&args);
        assert_eq!(parsed.serial.as_deref(), Some("08101FDD4000BP"));
        assert_eq!(parsed.keymap_path.as_deref(), Some("wasd.conf"));
        assert!(parsed.no_audio);
        assert!(parsed.screen_off);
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
            } else if configured {
                if let Some((w, h, buf)) = dec.decode(&pkt.payload).unwrap() {
                    decoded_frame = Some((w, h, buf.len()));
                    break;
                }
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
