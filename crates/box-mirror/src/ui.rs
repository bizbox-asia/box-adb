//! On-screen quick bar drawing.

use crate::args::MirrorArgs;
use crate::input::BAR_HEIGHT;
use minifb::{Window, WindowOptions};

pub(crate) fn draw_quick_bar(buf: &mut [u32], width: usize, video_h: usize, screen_is_off: bool) {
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

/// Create the small input-capture window used by OTG mode (no video stream).
pub(crate) fn create_otg_window(opts: &MirrorArgs) -> Result<minifb::Window, String> {
    let title = opts
        .window_title
        .clone()
        .unwrap_or_else(|| "box-adb OTG input (Alt+F4 / Cmd+Q to quit)".to_owned());
    let mut window = Window::new(
        &title,
        480,
        160,
        WindowOptions {
            resize: false,
            topmost: opts.always_on_top,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    window.set_target_fps(opts.max_fps.unwrap_or(30).max(1));
    Ok(window)
}

/// Height of the status area above the quick bar in audio-only mode.
pub(crate) const AUDIO_STATUS_HEIGHT: usize = 80;

/// Width of the audio-only control window.
pub(crate) const AUDIO_WINDOW_WIDTH: usize = 450;

/// Render one audio-only frame: a dark status area with the quick bar below it.
/// Returns the pixels and the height of the status area (`video_h` for hit testing).
pub(crate) fn audio_only_frame(width: usize, screen_is_off: bool) -> (Vec<u32>, usize) {
    let mut buf = vec![0x0018_1C22u32; width * (AUDIO_STATUS_HEIGHT + BAR_HEIGHT)];
    draw_quick_bar(&mut buf, width, AUDIO_STATUS_HEIGHT, screen_is_off);
    (buf, AUDIO_STATUS_HEIGHT)
}

/// Create the small control window used when mirroring audio only (`--no-video`).
pub(crate) fn create_audio_window(
    opts: &MirrorArgs,
    serial: &str,
) -> Result<minifb::Window, String> {
    let title = opts
        .window_title
        .clone()
        .unwrap_or_else(|| {
            format!("{serial} (box-mirror: audio only | Back | Home | Screen-Off | Shot)")
        });
    let mut window = Window::new(
        &title,
        AUDIO_WINDOW_WIDTH,
        AUDIO_STATUS_HEIGHT + BAR_HEIGHT,
        WindowOptions {
            resize: false,
            topmost: opts.always_on_top,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    window.set_target_fps(opts.max_fps.unwrap_or(30).max(1));
    Ok(window)
}

/// Create the mirror window with the configured title, size and FPS.
pub(crate) fn create_window(opts: &MirrorArgs, serial: &str) -> Result<minifb::Window, String> {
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
    Ok(window)
}
