//! Interactive mirror window: session setup, event loop and teardown.

use std::env;
use std::fs::File;
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

use box_adb::{AdbClient, default_alias_path, load_aliases_checked, resolve_target};
use box_client::RemoteClient;
use box_proto::DisplayPowerMode;

use crate::args::{MirrorArgs, MirrorCleanupGuard};
use crate::clipboard::{host_clipboard_set, should_sync_device_clipboard};
use crate::device::{format_display_list, query_wm_size};
use crate::gpu;
use crate::input::BAR_HEIGHT;
use crate::legacy::start_legacy;
use crate::ui::draw_quick_bar;


/// Display power to apply when the mirror window closes.
///
/// `--power-off-on-close` always turns the screen off; otherwise a screen turned
/// off by `--screen-off` is restored unless `--no-cleanup` was requested.
pub(crate) fn exit_display_power(
    opts: &MirrorArgs,
    screen_was_off: bool,
) -> Option<DisplayPowerMode> {
    if opts.power_off_on_close {
        Some(DisplayPowerMode::Off)
    } else if screen_was_off && !opts.no_cleanup {
        Some(DisplayPowerMode::On)
    } else {
        None
    }
}

/// Measured frames per second from a frame-generation delta over the elapsed
/// window. Returns `None` until the window reaches one second so the first
/// report is not skewed by a short interval.
pub(crate) fn measured_fps(delta: u64, elapsed: std::time::Duration) -> Option<u32> {
    (elapsed >= std::time::Duration::from_secs(1)).then(|| {
        (delta as f64 * 1_000.0 / elapsed.as_millis().max(1) as f64).round() as u32
    })
}

/// Option-driven background actions shared by the windowed and headless loops.
struct SessionTickers {
    last_keep_active: std::time::Instant,
    last_clipboard_poll: std::time::Instant,
    last_fps_generation: u64,
    last_fps_at: std::time::Instant,
}

impl SessionTickers {
    fn new() -> Self {
        Self {
            last_keep_active: std::time::Instant::now(),
            last_clipboard_poll: std::time::Instant::now(),
            last_fps_generation: 0,
            last_fps_at: std::time::Instant::now(),
        }
    }

    fn tick(
        &mut self,
        opts: &MirrorArgs,
        ctrl: &mut RemoteClient,
        generation: u64,
        guard: &mut crate::clipboard::ClipboardLoopGuard,
        keep_active: bool,
    ) {
        // --print-fps: report the measured video frame rate once per second.
        if opts.print_fps
            && !opts.no_video
            && let Some(fps) = measured_fps(
                generation.saturating_sub(self.last_fps_generation),
                self.last_fps_at.elapsed(),
            )
        {
            eprintln!("box-mirror: {fps} fps");
            self.last_fps_generation = generation;
            self.last_fps_at = std::time::Instant::now();
        }
        // --keep-active: signal user activity on the device every few seconds
        // so the screen does not time out (matches scrcpy's 4 s interval).
        if keep_active && self.last_keep_active.elapsed() >= Duration::from_secs(4) {
            if ctrl
                .send_pipelined(&box_proto::ControlMsg::KeepActive)
                .is_ok()
            {
                let _ = ctrl.flush();
            }
            self.last_keep_active = std::time::Instant::now();
        }
        // Clipboard autosync: pull device clipboard changes to the host clipboard.
        if opts.clipboard_autosync && self.last_clipboard_poll.elapsed() >= Duration::from_secs(1) {
            if let Ok(text) = ctrl.get_clipboard()
                && should_sync_device_clipboard(guard, &text)
            {
                host_clipboard_set(&text);
            }
            self.last_clipboard_poll = std::time::Instant::now();
        }
    }
}

/// Headless session (`--no-window`): no window or input; stay alive for
/// recording / audio while ticking keep-active, clipboard autosync and FPS
/// reports, until the device connection goes away (or Ctrl+C).
fn run_headless(
    opts: &MirrorArgs,
    ctrl: &mut RemoteClient,
    mailbox: &gpu::LatestFrameMailbox,
    state: &mut crate::event::LoopState,
    keep_active: bool,
) {
    let mut tickers = SessionTickers::new();
    let mut ping_seq = 1u64;
    loop {
        thread::sleep(Duration::from_millis(500));
        if ctrl.ping(ping_seq).is_err() {
            break;
        }
        ping_seq += 1;
        tickers.tick(
            opts,
            ctrl,
            mailbox.generation(),
            &mut state.clipboard_guard,
            keep_active,
        );
    }
}

/// Shared teardown for the windowed and headless sessions.
fn finish_session(
    opts: &MirrorArgs,
    ctrl: &mut RemoteClient,
    state: &crate::event::LoopState,
    uhid_devices: &[box_proto::HidDeviceKind],
    cleanup: MirrorCleanupGuard,
) {
    if let Some(mode) = exit_display_power(opts, state.is_screen_off) {
        let _ = ctrl.set_display_power(mode);
    }
    for kind in uhid_devices {
        let _ = ctrl.destroy_uhid(*kind);
    }
    let _ = ctrl.shutdown();
    drop(cleanup);
}

pub(crate) fn run_gui(opts: MirrorArgs) -> Result<(), String> {
    if opts.otg {
        return crate::otg::run_otg(&opts);
    }

    // --direct-usb: serve ADB in-process over USB; fall back to the ADB server.
    let usb_server = if opts.direct_usb {
        match box_adb::usb_server::UsbAdbServer::start(opts.serial.as_deref()) {
            Ok(server) => Some(server),
            Err(error) => {
                eprintln!(
                    "box-mirror: warning: direct USB unavailable ({error}); using the ADB server"
                );
                None
            }
        }
    } else {
        None
    };
    let adb = match &usb_server {
        Some(server) => AdbClient::new(server.addr()).map_err(|error| error.to_string())?,
        None => AdbClient::connect_default().map_err(|e| e.to_string())?,
    };
    let aliases = load_aliases_checked(&default_alias_path()).map_err(|e| e.to_string())?;
    let mut devices = adb.list_devices().map_err(|e| e.to_string())?;
    if opts.select_usb {
        devices.retain(|d| !d.serial.contains(':'));
    } else if opts.select_tcpip {
        devices.retain(|d| d.serial.contains(':'));
    }
    let env_serial = env::var("ANDROID_SERIAL").ok().filter(|s| !s.is_empty());
    let target = opts.serial.as_deref().or(env_serial.as_deref());
    let serial = match resolve_target(&devices, &aliases, target) {
        Ok(serial) => serial,
        // --direct-usb: fall back to the physically attached USB device when
        // the ADB server device list is ambiguous or misses the target.
        Err(error) if opts.direct_usb => {
            let usb = box_adb::usb::list_usb_adb_devices().map_err(|e| e.to_string())?;
            let usb_serial = crate::device::select_usb_adb_target(&usb, target)?;
            resolve_target(&devices, &aliases, Some(&usb_serial)).map_err(|_| {
                format!(
                    "{error}; USB device {usb_serial} is attached but not available through the ADB server"
                )
            })?
        }
        Err(error) => return Err(error.to_string()),
    };

    if opts.list_displays {
        let agent = box_client::agent::embedded()
            .ok_or_else(|| "display listing requires the embedded box-adb agent".to_owned())?;
        let (mut client, _lease) = agent.connect_control(&adb, &serial)?;
        let displays = client.list_displays().map_err(|e| e.to_string())?;
        println!("{}", format_display_list(&displays));
        return Ok(());
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    let mut cleanup = MirrorCleanupGuard {
        adb: adb.clone(),
        serial: serial.clone(),
        restore_stay_awake: None,
        restore_show_touches: None,
        stop_flag: Arc::clone(&stop_flag),
        video_join: None,
        kill_legacy_server: false,
        no_cleanup: opts.no_cleanup,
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
        .map(|agent| {
            agent.start_mirror(
                &adb,
                &serial,
                !opts.no_video,
                !opts.no_audio,
                u32::from(opts.max_size),
                &opts.video,
            )
        })
        .transpose()?;
    let uhid_devices = opts.input.uhid_devices();
    if !uhid_devices.is_empty() && embedded.is_none() {
        return Err("UHID input requires the embedded box-adb agent".to_owned());
    }
    if opts.keep_active && embedded.is_none() {
        eprintln!("box-mirror: warning: --keep-active requires the embedded box-adb agent");
    }
    if opts.start_app.as_ref().is_some_and(|start| start.by_name) && embedded.is_none() {
        return Err("--start-app=?name requires the embedded box-adb agent".to_owned());
    }
    let legacy = if embedded.is_none() {
        if opts.video != box_proto::MirrorVideoConfig::default() {
            return Err(
                "display and camera mirror options require the embedded box-adb agent".to_owned(),
            );
        }
        cleanup.kill_legacy_server = true;
        Some(start_legacy(&adb, &serial, &opts)?)
    } else {
        None
    };
    let (ctrl_port, vid_port, aud_port) = match (&embedded, &legacy) {
        (Some(session), _) => (
            session.control_forward.port,
            session.video_forward.as_ref().map(|lease| lease.port),
            session.audio_forward.as_ref().map(|lease| lease.port),
        ),
        (_, Some((ctrl, video, audio))) => (
            ctrl.port,
            (!opts.no_video).then_some(video.port),
            audio.as_ref().map(|lease| lease.port),
        ),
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

    for kind in &uhid_devices {
        ctrl.create_uhid(*kind)
            .map_err(|error| format!("create UHID {} device: {error}", kind.as_str()))?;
    }

    // Tell the agent which audio source to capture before the audio socket connects.
    if !opts.no_audio && embedded.is_some() {
        ctrl.set_audio_config(
            opts.audio_source.direction(),
            box_proto::AudioCodec::Pcm16,
            48_000,
            2,
        )
        .map_err(|error| format!("configure device audio capture: {error}"))?;
    }

    if let Some(start) = &opts.start_app {
        let package = if start.by_name {
            ctrl.resolve_app(&start.name).map_err(|error| {
                format!(
                    "resolve app name '{}' (name lookup requires the embedded box-adb agent): {error}",
                    start.name
                )
            })?
        } else {
            start.name.clone()
        };
        if start.force_stop {
            adb.force_stop_app(&serial, &package)
                .map_err(|error| format!("force-stop {package}: {error}"))?;
        }
        let output = adb
            .launch_app(&serial, &package)
            .map_err(|error| format!("start app {package}: {error}"))?;
        let output = output.trim();
        if output.contains("No activities found") || output.contains("monkey aborted") {
            return Err(format!("start app {package}: {output}"));
        }
        eprintln!("box-mirror: started {package}");
    }

    if opts.screen_off {
        let _ = ctrl.set_display_power(DisplayPowerMode::Off);
    }

    let mut vid_sock = None;
    if let Some(vid_port) = vid_port {
        for _ in 0..30 {
            if let Ok(s) = TcpStream::connect(("127.0.0.1", vid_port)) {
                let _ = s.set_nodelay(true);
                vid_sock = Some(s);
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if vid_sock.is_none() {
            return Err("timed out waiting for device-server video socket".to_owned());
        }
    }

    if let Some(aport) = aud_port {
        crate::audio::spawn_audio_thread(aport);
    }

    let record_file = match opts.record_path.as_deref() {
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
    if let (Some(vid_port), Some(vid_sock)) = (vid_port, vid_sock) {
        let _ = vid_sock.set_read_timeout(Some(Duration::from_secs(2)));
        cleanup.video_join = Some(crate::stream::spawn_video_reader(
            vid_port,
            vid_sock,
            Arc::clone(&mailbox),
            box_proto::shm::shm_frame_path(&serial),
            Arc::clone(&stop_flag),
            record_file,
            opts.v4l2_sink.clone(),
        ));
    }

    let keep_active = opts.keep_active && embedded.is_some();
    if opts.no_window {
        let mut state = crate::event::LoopState::new(opts.screen_off);
        run_headless(&opts, &mut ctrl, &mailbox, &mut state, keep_active);
        finish_session(&opts, &mut ctrl, &state, &uhid_devices, cleanup);
        return Ok(());
    }

    let (phys_w, phys_h) = if let Some((width, height)) = opts
        .video
        .new_display
        .as_ref()
        .and_then(box_proto::NewDisplay::size)
    {
        (width as f32, height as f32)
    } else {
        query_wm_size(&adb, &serial, opts.video.display_id)
    };
    let mut window = if opts.no_video {
        crate::ui::create_audio_window(&opts, &serial)?
    } else {
        crate::ui::create_window(&opts, &serial)?
    };

    let mut keymap_state = crate::keymap::load_keymap(opts.keymap_path.as_deref())?;
    let mut state = crate::event::LoopState::new(opts.screen_off);
    let mut last_gen: u64 = u64::MAX;
    let mut last_screen_off = state.is_screen_off;
    let mut render_buf: Vec<u32> = vec![0u32; 720 * (1560 + BAR_HEIGHT)];
    let mut cur_vid_size = (720usize, 1560usize);
    let mut tickers = SessionTickers::new();
    while window.is_open() {
        let generation = mailbox.generation();
        tickers.tick(
            &opts,
            &mut ctrl,
            generation,
            &mut state.clipboard_guard,
            keep_active,
        );
        if opts.no_video {
            let (frame, video_h) =
                crate::ui::audio_only_frame(crate::ui::AUDIO_WINDOW_WIDTH, state.is_screen_off);
            let _ = window.update_with_buffer(
                &frame,
                crate::ui::AUDIO_WINDOW_WIDTH,
                video_h + BAR_HEIGHT,
            );
        } else {
            let cur_gen = generation;
            if cur_gen != last_gen || state.is_screen_off != last_screen_off {
                let mut updated = state.is_screen_off != last_screen_off && !render_buf.is_empty();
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
                    draw_quick_bar(&mut render_buf, w, h, state.is_screen_off);
                    let _ = window.update_with_buffer(&render_buf, w, h + BAR_HEIGHT);
                    last_screen_off = state.is_screen_off;
                } else {
                    window.update();
                }
            } else {
                window.update();
            }
        }
        let (cur_vid_w, cur_vid_h) = cur_vid_size;
        let (video_h, video_frac) = if opts.no_video {
            let total = crate::ui::AUDIO_STATUS_HEIGHT + BAR_HEIGHT;
            (
                crate::ui::AUDIO_STATUS_HEIGHT,
                crate::ui::AUDIO_STATUS_HEIGHT as f32 / total.max(1) as f32,
            )
        } else {
            (
                cur_vid_h,
                cur_vid_h as f32 / (cur_vid_h + BAR_HEIGHT).max(1) as f32,
            )
        };
        let (eff_w, eff_h) = if !opts.no_video && cur_vid_w > cur_vid_h && phys_w < phys_h {
            (phys_h, phys_w)
        } else {
            (phys_w, phys_h)
        };

        if crate::event::handle_input(
            &window,
            &mut ctrl,
            &adb,
            &serial,
            &opts,
            &mut keymap_state,
            eff_w,
            eff_h,
            video_frac,
            video_h,
            &mut state,
        ) {
            break;
        }
    }

    if let Some(ref mut km) = keymap_state {
        for m in km.release_all() {
            let _ = ctrl.send_pipelined(&m);
        }
        let _ = ctrl.flush();
    }
    finish_session(&opts, &mut ctrl, &state, &uhid_devices, cleanup);
    Ok(())
}
