//! ARGB → YUYV conversion tests for the V4L2 webcam sink.

use crate::v4l2::argb_to_yuyv;

fn close(actual: u8, expected: i32) -> bool {
    (i32::from(actual) - expected).abs() <= 3
}

#[test]
fn issue_18_argb_to_yuyv_packs_bt601_limited_range_pairs() {
    // Two rows of two pixels: YUYV packs Y0 Y1 U V per pixel pair.
    let pixels = [0x00FF_0000u32, 0x00FF_0000, 0x0000_FF00, 0x0000_FF00];
    let out = argb_to_yuyv(&pixels, 2, 2);
    assert_eq!(out.len(), 2 * 2 * 2);
    // Red
    assert!(close(out[0], 82) && close(out[2], 82), "{out:?}");
    assert!(close(out[1], 90) && close(out[3], 240), "{out:?}");
    // Green
    assert!(close(out[4], 145) && close(out[6], 145), "{out:?}");
    assert!(close(out[5], 54) && close(out[7], 34), "{out:?}");
}

#[test]
fn issue_18_argb_to_yuyv_handles_black_white_blue_and_odd_width() {
    assert_eq!(
        argb_to_yuyv(&[0x0000_0000, 0x0000_0000], 2, 1),
        vec![16, 128, 16, 128]
    );
    assert_eq!(
        argb_to_yuyv(&[0x00FF_FFFF, 0x00FF_FFFF], 2, 1),
        vec![235, 128, 235, 128]
    );
    let blue = argb_to_yuyv(&[0x0000_00FF, 0x0000_00FF], 2, 1);
    assert!(close(blue[0], 41), "{blue:?}");
    assert!(close(blue[1], 240) && close(blue[3], 110), "{blue:?}");

    // YUYV needs pixel pairs: an odd width drops the trailing column instead of panicking.
    let odd = argb_to_yuyv(&[0x0000_0000, 0x00FF_FFFF, 0x00FF_FFFF], 3, 1);
    assert_eq!(odd.len(), 4);
}
