//! Screenshot capture helpers for `box-adb device screenshot`.
//!
//! Shared by the direct CLI path and the resident daemon path. They add three
//! guarantees the original call sites lacked:
//! - the destination file is replaced atomically and only after a successful
//!   capture, so a reader never sees a partial frame;
//! - on any capture/write failure the destination is removed, so a previous
//!   frame can never be mistaken for this capture;
//! - a transient empty fast-socket frame is retried with a bounded time budget,
//!   then falls back to `screencap -p` instead of failing the command outright.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use box_adb::AdbClient;
use box_proto::scale_image_for_max_size;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ColorType, ImageEncoder};

pub use box_adb::write_atomic;

const FRAME_ATTEMPTS: u32 = 3;
const FRAME_BACKOFF: Duration = Duration::from_millis(120);
/// Stop retrying the fast socket once this much time has elapsed. A hung
/// `get_frame` (30 s socket timeout) must not be multiplied by `FRAME_ATTEMPTS`.
const FRAME_RETRY_BUDGET: Duration = Duration::from_secs(5);

/// Write `data` to `path` atomically; on error remove any existing destination
/// so a stale frame can never be read as the result of this capture.
pub fn write_capture_file(path: &Path, data: &[u8]) -> Result<(), String> {
    match write_atomic(path, data) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(path);
            Err(error)
        }
    }
}

/// Capture a frame and write it to `path`.
///
/// On any failure (capture or write) the destination is removed instead of left
/// holding a previous frame, so a reader can never mistake stale bytes for this
/// capture.
pub fn save_capture(
    path: &Path,
    max_size: u16,
    grab: impl FnMut() -> Result<(u16, u16, Vec<u8>), String>,
    fallback: impl FnMut() -> Result<Vec<u8>, String>,
) -> Result<(u16, u16, usize), String> {
    let (w, h, data) = match capture_jpeg(max_size, grab, fallback) {
        Ok(captured) => captured,
        Err(error) => {
            let _ = fs::remove_file(path);
            return Err(error);
        }
    };
    write_capture_file(path, &data)?;
    Ok((w, h, data.len()))
}

/// `screencap -p` fallback pull for `save_capture`.
///
/// Reuses the MCP helper so the fallback targets the current physical display
/// and checks the shell exit status instead of silently accepting an error.
pub fn screencap_png(client: &AdbClient, serial: &str) -> Result<Vec<u8>, String> {
    box_mcp::capture_screencap(client, serial)
}

/// Grab a frame from the fast socket with retries, then fall back to `screencap -p`.
///
/// `fallback` returns the raw PNG bytes produced by `screencap -p`.
pub fn capture_jpeg(
    max_size: u16,
    grab: impl FnMut() -> Result<(u16, u16, Vec<u8>), String>,
    fallback: impl FnMut() -> Result<Vec<u8>, String>,
) -> Result<(u16, u16, Vec<u8>), String> {
    capture_jpeg_with_limits(
        max_size,
        FRAME_ATTEMPTS,
        FRAME_BACKOFF,
        FRAME_RETRY_BUDGET,
        grab,
        fallback,
    )
}

fn capture_jpeg_with_limits(
    max_size: u16,
    attempts: u32,
    backoff: Duration,
    retry_budget: Duration,
    mut grab: impl FnMut() -> Result<(u16, u16, Vec<u8>), String>,
    mut fallback: impl FnMut() -> Result<Vec<u8>, String>,
) -> Result<(u16, u16, Vec<u8>), String> {
    let started = Instant::now();
    let mut last_err = String::new();
    for attempt in 0..attempts {
        match grab() {
            Ok((w, h, data)) if !data.is_empty() => return Ok((w, h, data)),
            Ok(_) => last_err = "fast socket returned an empty frame".to_owned(),
            Err(error) => last_err = error,
        }
        if attempt + 1 < attempts && started.elapsed() < retry_budget {
            thread::sleep(backoff);
            continue;
        }
        break;
    }
    let png = fallback()
        .map_err(|error| format!("screencap fallback failed: {error} (fast socket: {last_err})"))?;
    if png.is_empty() {
        return Err(format!(
            "screencap -p returned no data (fast socket: {last_err})"
        ));
    }
    encode_screencap(&png, max_size).map_err(|error| format!("{error} (fast socket: {last_err})"))
}

/// Convert `screencap -p` PNG bytes into the JPEG the fast path would have produced.
fn encode_screencap(png: &[u8], max_size: u16) -> Result<(u16, u16, Vec<u8>), String> {
    let frame = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map_err(|e| format!("decode screencap png: {e}"))?;
    let src_w = u16::try_from(frame.width())
        .map_err(|_| "screencap width out of range".to_owned())?;
    let src_h = u16::try_from(frame.height())
        .map_err(|_| "screencap height out of range".to_owned())?;
    // Same integer scaling as the fast path (`box_proto::scale_image_for_max_size`)
    // so fallback frames have exactly the dimensions the fast path would return.
    let (out_w, out_h) = scale_image_for_max_size(src_w, src_h, max_size)
        .map_err(|e| format!("scale screencap: {e}"))?;
    let (out_w, out_h) = (u32::from(out_w), u32::from(out_h));
    let frame = if (out_w, out_h) == (frame.width(), frame.height()) {
        frame
    } else {
        frame.resize_exact(out_w, out_h, FilterType::Triangle)
    };
    let rgb = frame.to_rgb8();
    let mut jpeg = Vec::new();
    let encoder = JpegEncoder::new_with_quality(Cursor::new(&mut jpeg), 85);
    encoder
        .write_image(rgb.as_raw(), out_w, out_h, ColorType::Rgb8.into())
        .map_err(|e| format!("encode screenshot jpeg: {e}"))?;
    Ok((out_w as u16, out_h as u16, jpeg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(width, height, image::Rgb([10, 20, 30]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn tmp_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "box-frame-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_atomic_replaces_file_and_leaves_no_temp() {
        let dir = tmp_dir("atomic");
        let path = dir.join("atomic.jpg");
        fs::write(&path, b"old").unwrap();
        write_atomic(&path, b"new-bytes").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new-bytes");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "atomic.jpg")
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn retries_then_succeeds_without_fallback() {
        let attempts = Arc::new(AtomicU64::new(0));
        let counter = attempts.clone();
        let (w, h, data) = capture_jpeg(
            0,
            move || {
                let n = counter.fetch_add(1, Ordering::SeqCst);
                if n < 2 {
                    Err("getFrame returned empty".to_owned())
                } else {
                    Ok((720, 1600, vec![1, 2, 3]))
                }
            },
            || panic!("fallback must not run"),
        )
        .unwrap();
        assert_eq!((w, h, data.len()), (720, 1600, 3));
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn falls_back_to_screencap_after_retries() {
        let calls = Arc::new(Mutex::new(0));
        let counter = calls.clone();
        let png = png_bytes(720, 1600);
        let (w, h, data) = capture_jpeg(
            720,
            || {
                *counter.lock().unwrap() += 1;
                Err("getFrame returned empty".to_owned())
            },
            || Ok(png.clone()),
        )
        .unwrap();
        assert_eq!(*calls.lock().unwrap(), 3);
        assert_eq!((w, h), (324, 720));
        assert_eq!(data[..2], [0xFF, 0xD8]);
    }

    #[test]
    fn fallback_scaling_matches_fast_path_integer_rounding() {
        // Fast path: (5 * 3) / 10 = 1 (integer division), so 5x10 -> 1x3.
        // Floating-point rounding would have produced 2x3.
        let (w, h, data) = capture_jpeg(
            3,
            || Err("getFrame returned empty".to_owned()),
            || Ok(png_bytes(5, 10)),
        )
        .unwrap();
        assert_eq!((w, h), (1, 3));
        assert_eq!(data[..2], [0xFF, 0xD8]);
    }

    #[test]
    fn stops_retrying_after_retry_budget() {
        let calls = Arc::new(AtomicU64::new(0));
        let counter = calls.clone();
        let (w, h, _) = capture_jpeg_with_limits(
            0,
            3,
            Duration::from_millis(10),
            Duration::from_millis(20),
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(30));
                Err("slow timeout".to_owned())
            },
            || Ok(png_bytes(4, 4)),
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!((w, h), (4, 4));
    }

    #[test]
    fn save_capture_removes_stale_destination_on_failure() {
        let dir = tmp_dir("stale");
        let path = dir.join("stale.jpg");
        fs::write(&path, b"previous frame").unwrap();
        let error = save_capture(
            &path,
            0,
            || Err("getFrame returned empty".to_owned()),
            || Err("screencap failed".to_owned()),
        )
        .unwrap_err();
        assert!(error.contains("screencap failed"), "{error}");
        assert!(!path.exists(), "failed capture must not leave a stale file behind");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_capture_writes_new_frame_on_success() {
        let dir = tmp_dir("fresh");
        let path = dir.join("fresh.jpg");
        fs::write(&path, b"previous frame").unwrap();
        let (w, h, bytes) = save_capture(
            &path,
            0,
            || Ok((100, 200, vec![0xFF, 0xD8, 0xFF])),
            || panic!("fallback must not run"),
        )
        .unwrap();
        assert_eq!((w, h, bytes), (100, 200, 3));
        assert_eq!(fs::read(&path).unwrap(), vec![0xFF, 0xD8, 0xFF]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reports_both_failures_when_fallback_also_fails() {
        let error = capture_jpeg(0, || Err("fast boom".to_owned()), || Err("adb gone".to_owned()))
            .unwrap_err();
        assert!(error.contains("adb gone"), "{error}");
        assert!(error.contains("fast boom"), "{error}");
    }
}
