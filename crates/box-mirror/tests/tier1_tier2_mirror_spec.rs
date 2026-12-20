//! Executable specification & contract test suite for cross-platform `box-mirror`:
//! - **Tier 1**: Cross-platform Windows + Linux + macOS mirror (`FrameDecoder` trait,
//!   `openh264` YUV420->RGB32 packing, OS-aware modifier routing, `arboard` clipboard loop guard,
//!   OS-independent CLI flag parsing).
//! - **Tier 2**: High-speed Zero-Copy GPU pipeline (`wgpu` + `gpu-video` Vulkan Video /
//!   VideoToolbox Metal / Media Foundation fallback chain, 1-slot latest-frame mailbox,
//!   warm re-attach <30ms first-frame budget, 12-device concurrent stream isolation).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// ============================================================================
// Shared Contract Types (Target Architecture for Tier 1 & Tier 2)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostOs {
    MacOs,
    Windows,
    Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecoderBackend {
    VideoToolboxZeroCopy,
    VideoToolboxCpu,
    VulkanVideoZeroCopy,
    WindowsMediaFoundation,
    LinuxVaApi,
    OpenH264Cpu,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FrameSurface {
    /// Tier 1 path: CPU ARGB buffer (`0x00RRGGBB`) compatible with `minifb`.
    CpuArgb {
        width: usize,
        height: usize,
        pixels: Vec<u32>,
    },
    /// Tier 2 path: Zero-copy GPU texture handle (`CVMetalTexture` / `VkImage` / `ID3D11Texture2D`)
    /// handed straight to `wgpu` without touching CPU RAM.
    GpuTexture {
        width: usize,
        height: usize,
        texture_id: u64,
    },
}

trait FrameDecoder: Send {
    fn backend(&self) -> DecoderBackend;
    fn configure(&mut self, sps_pps: &[u8]) -> Result<(), String>;
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<FrameSurface>, String>;
}

/// Convert packed RGB888 (e.g., `openh264::DecodedYUV::write_rgb8`) to `minifb` `0x00RRGGBB`.
fn rgb8_to_argb32(rgb: &[u8]) -> Vec<u32> {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .map(|px| ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | (px[2] as u32))
        .collect()
}

/// Convert BT.601 limited/full YUV420p plane data into `0x00RRGGBB` `Vec<u32>`.
fn yuv420p_to_argb32(y: &[u8], u: &[u8], v: &[u8], w: usize, h: usize) -> Vec<u32> {
    let mut out = vec![0u32; w * h];
    let uv_w = w.div_ceil(2);
    for row in 0..h {
        for col in 0..w {
            let yv = y[row * w + col] as f32;
            let uv_idx = (row / 2) * uv_w + (col / 2);
            let uv = u[uv_idx] as f32 - 128.0;
            let vv = v[uv_idx] as f32 - 128.0;
            let r = (yv + 1.402 * vv).round().clamp(0.0, 255.0) as u32;
            let g = (yv - 0.344136 * uv - 0.714136 * vv)
                .round()
                .clamp(0.0, 255.0) as u32;
            let b = (yv + 1.772 * uv).round().clamp(0.0, 255.0) as u32;
            out[row * w + col] = (r << 16) | (g << 8) | b;
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModifierRole {
    DeviceShortcut,
    AppClipboardOrCtrl,
    WindowClose,
    None,
}

fn classify_shortcut_role(
    os: HostOs,
    alt_held: bool,
    cmd_held: bool,
    ctrl_held: bool,
    key: &str,
) -> ModifierRole {
    match os {
        HostOs::MacOs => {
            if cmd_held && matches!(key, "q" | "w") {
                ModifierRole::WindowClose
            } else if cmd_held || ctrl_held {
                ModifierRole::AppClipboardOrCtrl
            } else if alt_held {
                ModifierRole::DeviceShortcut
            } else {
                ModifierRole::None
            }
        }
        HostOs::Windows | HostOs::Linux => {
            if alt_held && key == "f4" {
                ModifierRole::WindowClose
            } else if ctrl_held {
                ModifierRole::AppClipboardOrCtrl
            } else if alt_held {
                ModifierRole::DeviceShortcut
            } else {
                ModifierRole::None
            }
        }
    }
}

fn decoder_priority_for(os: HostOs) -> &'static [DecoderBackend] {
    match os {
        HostOs::MacOs => &[
            DecoderBackend::VideoToolboxZeroCopy,
            DecoderBackend::VideoToolboxCpu,
            DecoderBackend::OpenH264Cpu,
        ],
        HostOs::Windows => &[
            DecoderBackend::VulkanVideoZeroCopy,
            DecoderBackend::WindowsMediaFoundation,
            DecoderBackend::OpenH264Cpu,
        ],
        HostOs::Linux => &[
            DecoderBackend::VulkanVideoZeroCopy,
            DecoderBackend::LinuxVaApi,
            DecoderBackend::OpenH264Cpu,
        ],
    }
}

fn select_decoder_backend<F>(os: HostOs, mut try_init: F) -> Result<DecoderBackend, String>
where
    F: FnMut(DecoderBackend) -> Result<(), String>,
{
    let mut last_err = String::from("no decoder backends configured");
    for &backend in decoder_priority_for(os) {
        match try_init(backend) {
            Ok(()) => return Ok(backend),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 1-slot latest-frame mailbox (Tier 2): overwrites stale frames so latency never queues up.
struct LatestFrameMailbox {
    slot: Mutex<Option<FrameSurface>>,
    generation: AtomicU64,
    dropped: AtomicUsize,
}

impl LatestFrameMailbox {
    fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            generation: AtomicU64::new(0),
            dropped: AtomicUsize::new(0),
        }
    }

    fn publish(&self, frame: FrameSurface) {
        if let Ok(mut guard) = self.slot.lock() {
            if guard.is_some() {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            *guard = Some(frame);
            self.generation.fetch_add(1, Ordering::Release);
        }
    }

    fn take_latest(&self) -> Option<(u64, FrameSurface)> {
        let mut guard = self.slot.lock().ok()?;
        let frame = guard.take()?;
        Some((self.generation.load(Ordering::Acquire), frame))
    }
}

struct MockSwDecoder {
    configured: bool,
    width: usize,
    height: usize,
}

impl FrameDecoder for MockSwDecoder {
    fn backend(&self) -> DecoderBackend {
        DecoderBackend::OpenH264Cpu
    }

    fn configure(&mut self, sps_pps: &[u8]) -> Result<(), String> {
        if sps_pps.len() < 4 || &sps_pps[0..4] != b"\x00\x00\x00\x01" {
            return Err("invalid Annex-B SPS/PPS start code".to_owned());
        }
        self.configured = true;
        Ok(())
    }

    fn decode(&mut self, annexb: &[u8]) -> Result<Option<FrameSurface>, String> {
        if !self.configured {
            return Err("decoder not configured with SPS/PPS".to_owned());
        }
        if annexb.is_empty() {
            return Ok(None);
        }
        let pixels = vec![0x0011_2233u32; self.width * self.height];
        Ok(Some(FrameSurface::CpuArgb {
            width: self.width,
            height: self.height,
            pixels,
        }))
    }
}

// ============================================================================
// TIER 1 TESTS: Cross-Platform Windows + Linux + macOS Mirror
// ============================================================================

#[test]
fn tier1_decoder_trait_contract_configures_sps_pps_and_decodes_argb() {
    let mut dec = MockSwDecoder {
        configured: false,
        width: 720,
        height: 1280,
    };
    assert_eq!(dec.backend(), DecoderBackend::OpenH264Cpu);

    // Must reject decode before SPS/PPS configuration.
    assert!(dec.decode(b"\x00\x00\x00\x01\x65frame").is_err());

    // Must reject malformed SPS/PPS without Annex-B start code.
    assert!(dec.configure(b"bad-header").is_err());

    // Valid SPS/PPS then IDR frame produces 0x00RRGGBB buffer with exact w*h length.
    dec.configure(b"\x00\x00\x00\x01\x67sps\x00\x00\x00\x01\x68pps")
        .unwrap();
    let surface = dec.decode(b"\x00\x00\x00\x01\x65idr").unwrap().unwrap();
    match surface {
        FrameSurface::CpuArgb {
            width,
            height,
            pixels,
        } => {
            assert_eq!((width, height), (720, 1280));
            assert_eq!(pixels.len(), 720 * 1280);
            assert_eq!(pixels[0] >> 24, 0, "top byte must be 0x00 for minifb");
        }
        _ => panic!("expected CpuArgb surface from OpenH264Cpu"),
    }
}

#[test]
fn tier1_yuv420_and_rgb8_packing_matches_minifb_0x00rrggbb() {
    // RGB8 -> 0x00RRGGBB (exact openh264 write_rgb8 bridge).
    let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0];
    let packed = rgb8_to_argb32(&rgb);
    assert_eq!(
        packed,
        vec![0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0x00FF_FFFF, 0x0000_0000]
    );

    // YUV420p -> 0x00RRGGBB (pure black Y=0,U=128,V=128 and pure white Y=255,U=128,V=128).
    let y_black = vec![0u8; 4];
    let uv_neutral = vec![128u8; 1];
    assert_eq!(
        yuv420p_to_argb32(&y_black, &uv_neutral, &uv_neutral, 2, 2),
        vec![0x0000_0000; 4]
    );

    let y_white = vec![255u8; 4];
    assert_eq!(
        yuv420p_to_argb32(&y_white, &uv_neutral, &uv_neutral, 2, 2),
        vec![0x00FF_FFFF; 4]
    );
}

#[test]
fn tier1_cross_platform_modifier_mapping_macos_vs_win_linux() {
    // macOS: Option = device shortcuts, Cmd = app/clipboard, Cmd+Q/W = close window.
    assert_eq!(
        classify_shortcut_role(HostOs::MacOs, true, false, false, "o"),
        ModifierRole::DeviceShortcut
    );
    assert_eq!(
        classify_shortcut_role(HostOs::MacOs, false, true, false, "c"),
        ModifierRole::AppClipboardOrCtrl
    );
    assert_eq!(
        classify_shortcut_role(HostOs::MacOs, false, true, false, "q"),
        ModifierRole::WindowClose
    );

    // Windows & Linux: Alt = device shortcuts, Ctrl = app/clipboard, Alt+F4 = close window.
    for os in [HostOs::Windows, HostOs::Linux] {
        assert_eq!(
            classify_shortcut_role(os, true, false, false, "o"),
            ModifierRole::DeviceShortcut
        );
        assert_eq!(
            classify_shortcut_role(os, false, false, true, "c"),
            ModifierRole::AppClipboardOrCtrl
        );
        assert_eq!(
            classify_shortcut_role(os, true, false, false, "f4"),
            ModifierRole::WindowClose
        );
        // Ctrl+S must go to Android app, never hijack as AppSwitch.
        assert_eq!(
            classify_shortcut_role(os, false, false, true, "s"),
            ModifierRole::AppClipboardOrCtrl
        );
    }
}

#[test]
fn tier1_host_clipboard_adapter_contract_prevents_echo_loop() {
    // Simulates OS-agnostic clipboard backend (arboard) + sequence loop guard.
    struct MockHostClipboard {
        text: Mutex<String>,
        last_applied_seq: AtomicU64,
    }
    impl MockHostClipboard {
        fn apply_from_device(&self, seq: u64, content: &str) -> bool {
            let prev = self.last_applied_seq.swap(seq, Ordering::AcqRel);
            if prev == seq {
                return false;
            }
            *self.text.lock().unwrap() = content.to_owned();
            true
        }
    }

    let cb = MockHostClipboard {
        text: Mutex::new(String::new()),
        last_applied_seq: AtomicU64::new(0),
    };
    assert!(cb.apply_from_device(1, "Xin chào Windows & Linux"));
    assert!(!cb.apply_from_device(1, "Xin chào Windows & Linux"));
    assert_eq!(*cb.text.lock().unwrap(), "Xin chào Windows & Linux");
    assert!(cb.apply_from_device(2, "Updated"));
    assert_eq!(*cb.text.lock().unwrap(), "Updated");
}

#[test]
fn tier1_gate_cargo_toml_enables_box_mirror_on_windows_and_linux() {
    let cli_toml = std::fs::read_to_string("../box-device-cli/Cargo.toml").unwrap();
    assert!(
        !cli_toml.contains("[target.'cfg(target_os = \"macos\")'.dependencies]\nbox-mirror"),
        "box-mirror should be a universal dependency for macOS, Windows, and Linux"
    );
    let mirror_toml = std::fs::read_to_string("Cargo.toml").unwrap();
    assert!(
        mirror_toml.contains("openh264") && mirror_toml.contains("arboard"),
        "box-mirror Cargo.toml should include openh264 (non-macOS) and arboard"
    );
}

// ============================================================================
// TIER 2 TESTS: Zero-Copy GPU Pipeline + Warm Re-Attach (<30ms) + Multi-Device
// ============================================================================

#[test]
fn tier2_decoder_backend_selection_prefers_hw_with_sw_fallback() {
    // macOS prefers VideoToolboxZeroCopy; falls back to VideoToolboxCpu, then OpenH264Cpu.
    assert_eq!(
        select_decoder_backend(HostOs::MacOs, |_| Ok(())).unwrap(),
        DecoderBackend::VideoToolboxZeroCopy
    );
    assert_eq!(
        select_decoder_backend(HostOs::MacOs, |b| {
            if b == DecoderBackend::VideoToolboxZeroCopy {
                Err("Metal unavailable".to_owned())
            } else {
                Ok(())
            }
        })
        .unwrap(),
        DecoderBackend::VideoToolboxCpu
    );

    // Windows prefers VulkanVideoZeroCopy -> MediaFoundation -> OpenH264Cpu.
    assert_eq!(
        select_decoder_backend(HostOs::Windows, |b| {
            if b == DecoderBackend::VulkanVideoZeroCopy {
                Err("no Vulkan Video extension".to_owned())
            } else {
                Ok(())
            }
        })
        .unwrap(),
        DecoderBackend::WindowsMediaFoundation
    );

    // Linux headless/VM without Vulkan Video or VA-API falls back cleanly to OpenH264Cpu.
    assert_eq!(
        select_decoder_backend(HostOs::Linux, |b| {
            if b == DecoderBackend::OpenH264Cpu {
                Ok(())
            } else {
                Err("no GPU device".to_owned())
            }
        })
        .unwrap(),
        DecoderBackend::OpenH264Cpu
    );
}

#[test]
fn tier2_zero_copy_gpu_handoff_transfers_handle_without_cpu_pixel_copy() {
    let mailbox = LatestFrameMailbox::new();
    let start = Instant::now();
    for id in 1..=1000u64 {
        mailbox.publish(FrameSurface::GpuTexture {
            width: 1440,
            height: 3120,
            texture_id: id,
        });
    }
    let elapsed = start.elapsed();

    let (frame_gen, latest) = mailbox.take_latest().expect("latest GPU frame present");
    assert_eq!(frame_gen, 1000);
    assert_eq!(
        latest,
        FrameSurface::GpuTexture {
            width: 1440,
            height: 3120,
            texture_id: 1000,
        }
    );
    // 1000 GPU handle publications must stay orders of magnitude faster than copying 1000x18MB CPU frames.
    assert!(
        elapsed < Duration::from_millis(50),
        "zero-copy GPU handoff should stay well under 50ms for 1000 frames, took {elapsed:?}"
    );
}

#[test]
fn tier2_latest_frame_mailbox_drops_stale_frames_under_load() {
    let mailbox = LatestFrameMailbox::new();
    for id in 1..=50u64 {
        mailbox.publish(FrameSurface::GpuTexture {
            width: 1080,
            height: 2340,
            texture_id: id,
        });
    }
    // 49 stale frames must have been dropped so render thread never falls behind.
    assert_eq!(mailbox.dropped.load(Ordering::Relaxed), 49);
    let (_, frame) = mailbox.take_latest().unwrap();
    assert_eq!(
        frame,
        FrameSurface::GpuTexture {
            width: 1080,
            height: 2340,
            texture_id: 50,
        }
    );
    assert!(mailbox.take_latest().is_none());
}

#[test]
fn tier2_warm_reattach_first_frame_latency_budget_under_30ms() {
    // Simulates a warm on-device agent already listening on a forwarded TCP socket:
    // re-attaching must receive SPS/PPS + first IDR frame in <30 ms (vs ~1,500 ms scrcpy cold start).
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let agent = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = sock.set_nodelay(true);
        // Send 4-byte length-prefixed SPS/PPS config + 4-byte length-prefixed IDR frame.
        let sps = b"\x00\x00\x00\x01\x67sps\x00\x00\x00\x01\x68pps";
        let idr = b"\x00\x00\x00\x01\x65idr_keyframe_payload";
        sock.write_all(&(sps.len() as u32).to_be_bytes()).unwrap();
        sock.write_all(sps).unwrap();
        sock.write_all(&(idr.len() as u32).to_be_bytes()).unwrap();
        sock.write_all(idr).unwrap();
        sock.flush().unwrap();
    });

    let t0 = Instant::now();
    let mut sock = std::net::TcpStream::connect(addr).unwrap();
    let _ = sock.set_nodelay(true);

    let mut read_pkt = || -> Vec<u8> {
        let mut len_buf = [0u8; 4];
        sock.read_exact(&mut len_buf).unwrap();
        let len = u32::from_be_bytes(len_buf) as usize;
        let mut buf = vec![0u8; len];
        sock.read_exact(&mut buf).unwrap();
        buf
    };

    let sps = read_pkt();
    let idr = read_pkt();
    let mut dec = MockSwDecoder {
        configured: false,
        width: 64,
        height: 64,
    };
    dec.configure(&sps).unwrap();
    let first_frame = dec.decode(&idr).unwrap();
    let elapsed = t0.elapsed();

    agent.join().unwrap();
    assert!(first_frame.is_some());
    assert!(
        elapsed < Duration::from_millis(30),
        "warm re-attach first-frame latency must stay under 30ms budget, took {elapsed:?}"
    );
}

#[test]
fn tier2_multi_device_concurrent_streams_isolated_and_bounded() {
    // 12 concurrent devices streaming GPU textures simultaneously with zero cross-talk.
    const DEVICES: usize = 12;
    const FRAMES_PER_DEVICE: u64 = 120;

    let stop = Arc::new(AtomicBool::new(false));
    let mailboxes: Vec<Arc<LatestFrameMailbox>> =
        (0..DEVICES).map(|_| Arc::new(LatestFrameMailbox::new())).collect();

    let mut producers = Vec::with_capacity(DEVICES);
    for (dev_idx, mb) in mailboxes.iter().enumerate() {
        let mb_bg = Arc::clone(mb);
        let stop_bg = Arc::clone(&stop);
        producers.push(thread::spawn(move || {
            for seq in 1..=FRAMES_PER_DEVICE {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                let unique_id = ((dev_idx as u64) << 32) | seq;
                mb_bg.publish(FrameSurface::GpuTexture {
                    width: 720,
                    height: 1560,
                    texture_id: unique_id,
                });
            }
        }));
    }

    for p in producers {
        p.join().unwrap();
    }
    stop.store(true, Ordering::Relaxed);

    for (dev_idx, mb) in mailboxes.iter().enumerate() {
        let (frame_gen, frame) = mb.take_latest().expect("each device must have latest frame");
        assert_eq!(frame_gen, FRAMES_PER_DEVICE);
        let expected_id = ((dev_idx as u64) << 32) | FRAMES_PER_DEVICE;
        assert_eq!(
            frame,
            FrameSurface::GpuTexture {
                width: 720,
                height: 1560,
                texture_id: expected_id,
            },
            "device {dev_idx} stream must remain isolated"
        );
        // Bounded 1-slot mailbox guarantees at least FRAMES_PER_DEVICE - 1 drops (no memory blowup).
        assert_eq!(
            mb.dropped.load(Ordering::Relaxed),
            (FRAMES_PER_DEVICE - 1) as usize
        );
    }
}

#[test]
fn tier2_gate_cargo_toml_wires_wgpu_and_gpu_video() {
    let mirror_toml = std::fs::read_to_string("Cargo.toml").unwrap();
    assert!(
        mirror_toml.contains("wgpu") && mirror_toml.contains("winit"),
        "Tier 2 should wire wgpu + winit for cross-platform zero-copy GPU rendering"
    );
    assert!(
        mirror_toml.contains("gpu-video"),
        "Tier 2 should wire gpu-video (Vulkan Video) for Windows/Linux hardware H.264 decode"
    );
}

#[test]
fn tier2_real_gpu_module_mailbox_backend_and_wgpu_pipeline() {
    use box_mirror::gpu::{
        FrameSurface as RealSurface, GpuContext, LatestFrameMailbox as RealMailbox,
        backend_priority, default_window_logical_size, select_best_backend,
    };

    assert!(!backend_priority().is_empty());
    let chosen = select_best_backend();
    assert!(backend_priority().contains(&chosen));
    assert_eq!(default_window_logical_size().width, 450);

    let mb = RealMailbox::new();
    mb.publish(RealSurface::CpuArgb {
        width: 2,
        height: 2,
        pixels: vec![0x00FF_0000; 4],
    });
    mb.publish(RealSurface::CpuArgb {
        width: 2,
        height: 2,
        pixels: vec![0x0000_FF00; 4],
    });
    assert_eq!(mb.dropped_count(), 1);
    let (gen_id, surf) = mb.take_latest().unwrap();
    assert_eq!(gen_id, 2);
    assert_eq!(surf.dimensions(), (2, 2));

    // If a real GPU adapter is available on this host, verify wgpu pipeline + texture upload end-to-end.
    if let Ok(ctx) = GpuContext::new() {
        let _pipeline = ctx.create_present_pipeline(wgpu::TextureFormat::Bgra8UnormSrgb);
        let tex = ctx.upload_argb_texture(2, 2, &[0x00FF_0000; 4]);
        let gpu_surf = RealSurface::GpuTexture {
            width: 2,
            height: 2,
            texture: Arc::new(tex),
        };
        assert_eq!(gpu_surf.dimensions(), (2, 2));
    }
}
