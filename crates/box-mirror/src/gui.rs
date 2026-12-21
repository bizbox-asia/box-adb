//! Interactive mirror window: session setup, event loop and teardown.

use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use box_adb::{AdbClient, default_alias_path, load_aliases_checked, resolve_target};
use box_client::RemoteClient;
use box_proto::{ControlMsg, DisplayPowerMode, TouchAction};

use crate::args::{MirrorArgs, MirrorCleanupGuard};
use crate::audio::AudioRingBuffer;
use crate::clipboard::{host_clipboard_get, host_clipboard_set};
use crate::decoder::create_platform_decoder;
use crate::device::query_wm_size;
use crate::gpu;
use crate::input::{
    BAR_HEIGHT, META_CTRL_ON, QuickAction, ShortcutAction, compute_key_metastate,
    is_window_close_shortcut_os, map_minifb_key, match_shortcut, minifb_key_char, pinch_points,
    quick_bar_hit_test, should_repeat_key,
};
use crate::keymap;
use crate::legacy::start_legacy;
use crate::stream::{read_audio_packet, read_video_packet};
use crate::ui::draw_quick_bar;


pub(crate) fn run_gui(opts: MirrorArgs) -> Result<(), String> {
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

    let embedded = box_client::agent::embedded()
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
    let shm_path_bg = box_proto::shm::shm_frame_path(&serial);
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
                            let _ = box_proto::shm::write_shm_frame(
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
