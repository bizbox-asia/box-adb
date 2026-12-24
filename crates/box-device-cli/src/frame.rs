//! Screenshot capture helpers for `box-adb device screenshot`.
//!
//! Shared by the direct CLI path and the resident daemon path. They add two
//! guarantees the original call sites lacked:
//! - the destination file is replaced atomically and only after a successful
//!   capture, so a failed grab never leaves a stale frame behind for a reader to
//!   mistake for new;
//! - a transient empty fast-socket frame is retried, then falls back to
//!   `screencap -p` instead of failing the command outright.

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use box_adb::AdbClient;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ColorType, ImageEncoder};

const FRAME_ATTEMPTS: u32 = 3;
const FRAME_BACKOFF: Duration = Duration::from_millis(120);

/// Write `data` to `path` through a temporary sibling file and an atomic rename.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("invalid screenshot path: {}", path.display()))?;
    let tmp = dir.join(format!(".{}.tmp-{}", file_name.to_string_lossy(), std::process::id()));
    let result = (|| -> Result<(), String> {
        let mut file =
            fs::File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
        file.write_all(data)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        file.sync_all()
            .map_err(|e| format!("sync {}: {e}", tmp.display()))?;
        fs::rename(&tmp, path)
            .map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Capture a frame and write it to `path`.
///
/// On failure the destination is removed instead of left holding a previous
/// frame, so a reader can never mistake stale bytes for this capture.
pub fn save_capture(
    path: &Path,
    max_size: u16,
    grab: impl FnMut() -> Result<(u16, u16, Vec<u8>), String>,
    fallback: impl FnMut() -> Result<Vec<u8>, String>,
) -> Result<(u16, u16, usize), String> {
    match capture_jpeg(max_size, grab, fallback) {
        Ok((w, h, data)) => {
            write_atomic(path, &data)?;
            Ok((w, h, data.len()))
        }
        Err(error) => {
            let _ = fs::remove_file(path);
            Err(error)
        }
    }
}

/// `screencap -p` fallback pull for `save_capture`.
pub fn screencap_png(client: &AdbClient, serial: &str) -> Result<Vec<u8>, String> {
    client
        .exec_out(serial, "screencap -p")
        .map_err(|error| error.to_string())
}

/// Grab a frame from the fast socket with retries, then fall back to `screencap -p`.
///
/// `fallback` returns the raw PNG bytes produced by `screencap -p`.
pub fn capture_jpeg(
    max_size: u16,
    mut grab: impl FnMut() -> Result<(u16, u16, Vec<u8>), String>,
    mut fallback: impl FnMut() -> Result<Vec<u8>, String>,
) -> Result<(u16, u16, Vec<u8>), String> {
    let mut last_err = String::new();
    for attempt in 0..FRAME_ATTEMPTS {
        match grab() {
            Ok((w, h, data)) if !data.is_empty() => return Ok((w, h, data)),
            Ok(_) => last_err = "fast socket returned an empty frame".to_owned(),
            Err(error) => last_err = error,
        }
        if attempt + 1 < FRAME_ATTEMPTS {
            thread::sleep(FRAME_BACKOFF);
        }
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
    let (src_w, src_h) = (frame.width(), frame.height());
    let (out_w, out_h) = scale_to_max(src_w, src_h, max_size);
    let frame = if (out_w, out_h) == (src_w, src_h) {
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

fn scale_to_max(width: u32, height: u32, max_size: u16) -> (u32, u32) {
    if max_size == 0 {
        return (width, height);
    }
    let limit = u32::from(max_size);
    let longest = width.max(height);
    if longest == 0 || longest <= limit {
        return (width, height);
    }
    let scale = f64::from(limit) / f64::from(longest);
    (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(width, height, image::Rgb([10, 20, 30]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn tmp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("box-frame-{}-{name}", std::process::id()))
    }

    #[test]
    fn write_atomic_replaces_file_and_leaves_no_temp() {
        let path = tmp_path("atomic.jpg");
        fs::write(&path, b"old").unwrap();
        write_atomic(&path, b"new-bytes").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new-bytes");
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp") || e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn retries_then_succeeds_without_fallback() {
        let attempts = Arc::new(AtomicUsize::new(0));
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
        let mut calls = 0;
        let png = png_bytes(720, 1600);
        let (w, h, data) = capture_jpeg(
            720,
            || {
                calls += 1;
                Err("getFrame returned empty".to_owned())
            },
            || Ok(png.clone()),
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!((w, h), (324, 720));
        assert_eq!(data[..2], [0xFF, 0xD8]);
    }

    #[test]
    fn save_capture_removes_stale_destination_on_failure() {
        let path = tmp_path("stale.jpg");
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
    }

    #[test]
    fn save_capture_writes_new_frame_on_success() {
        let path = tmp_path("fresh.jpg");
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
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn reports_both_failures_when_fallback_also_fails() {
        let error = capture_jpeg(0, || Err("fast boom".to_owned()), || Err("adb gone".to_owned()))
            .unwrap_err();
        assert!(error.contains("adb gone"), "{error}");
        assert!(error.contains("fast boom"), "{error}");
    }
}
