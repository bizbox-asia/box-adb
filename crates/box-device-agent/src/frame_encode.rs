//! Frame scaling and JPEG/PNG encoding for `GetFrame`, in Rust.
//!
//! Pure functions (no JNI) so they run in host tests; the Android bridge only
//! supplies the raw RGBA pixels.

use image::ExtendedColorType;
use image::ImageEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;

/// `GetFrame` format values, matching `box_proto::FrameFormat`.
pub const FORMAT_JPEG: i32 = 0;
pub const FORMAT_PNG: i32 = 1;
pub const FORMAT_RGBA: i32 = 2;

/// Scale when needed and encode. Returns `(width, height, payload)`.
///
/// Mirrors the old Java path: `max_size == 0` means no scaling, raw RGBA is
/// returned when it already fits, and everything else is encoded.
pub fn encode_frame(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_size: u16,
    format: i32,
    quality: u8,
) -> Option<(u16, u16, Vec<u8>)> {
    if width == 0 || height == 0 || rgba.len() < width as usize * height as usize * 4 {
        return None;
    }
    let (out_w, out_h) = if max_size > 0 {
        let (w, h) =
            box_proto::scale_image_for_max_size(width as u16, height as u16, max_size).ok()?;
        (u32::from(w), u32::from(h))
    } else {
        (width, height)
    };

    let pixels = if (out_w, out_h) == (width, height) {
        rgba.to_vec()
    } else {
        let source = image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
        image::imageops::resize(&source, out_w, out_h, image::imageops::FilterType::Nearest)
            .into_raw()
    };

    if format == FORMAT_RGBA {
        return Some((out_w as u16, out_h as u16, pixels));
    }

    let mut out = Vec::new();
    let encoded = if format == FORMAT_PNG {
        PngEncoder::new(&mut out)
            .write_image(&pixels, out_w, out_h, ExtendedColorType::Rgba8)
            .is_ok()
    } else {
        // The JPEG encoder has no alpha channel: drop it explicitly.
        let rgb: Vec<u8> = pixels
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();
        JpegEncoder::new_with_quality(&mut out, quality.clamp(10, 100))
            .encode(&rgb, out_w, out_h, ExtendedColorType::Rgb8)
            .is_ok()
    };
    encoded.then(|| (out_w as u16, out_h as u16, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: u32, height: u32) -> Vec<u8> {
        (0..width * height)
            .flat_map(|index| {
                [
                    (index % 251) as u8,
                    ((index * 7) % 251) as u8,
                    ((index * 13) % 251) as u8,
                    255,
                ]
            })
            .collect()
    }

    #[test]
    fn raw_rgba_within_the_limit_is_returned_as_is() {
        let pixels = gradient(4, 3);
        let (w, h, payload) = encode_frame(&pixels, 4, 3, 8, FORMAT_RGBA, 80).unwrap();
        assert_eq!((w, h), (4, 3));
        assert_eq!(payload, pixels);
    }

    #[test]
    fn raw_rgba_is_scaled_to_max_size() {
        let pixels = gradient(40, 20);
        let (w, h, payload) = encode_frame(&pixels, 40, 20, 10, FORMAT_RGBA, 80).unwrap();
        assert_eq!((w, h), (10, 5));
        assert_eq!(payload.len(), 10 * 5 * 4);
    }

    #[test]
    fn jpeg_and_png_have_their_magic_bytes() {
        let pixels = gradient(8, 8);
        let (w, h, jpeg) = encode_frame(&pixels, 8, 8, 8, FORMAT_JPEG, 75).unwrap();
        assert_eq!((w, h), (8, 8));
        assert_eq!(&jpeg[..3], &[0xFF, 0xD8, 0xFF]);

        let (_, _, png) = encode_frame(&pixels, 8, 8, 8, FORMAT_PNG, 75).unwrap();
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
    }

    #[test]
    fn zero_max_size_keeps_the_original_size() {
        let pixels = gradient(12, 6);
        let (w, h, _) = encode_frame(&pixels, 12, 6, 0, FORMAT_JPEG, 80).unwrap();
        assert_eq!((w, h), (12, 6));
    }

    #[test]
    fn short_or_empty_input_is_rejected() {
        assert!(encode_frame(&[], 0, 0, 8, FORMAT_JPEG, 80).is_none());
        assert!(encode_frame(&[1, 2, 3], 4, 4, 8, FORMAT_JPEG, 80).is_none());
    }
}
