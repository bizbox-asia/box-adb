//! V4L2 webcam sink (`--v4l2-sink`): expose the mirrored screen as a video
//! device on Linux, and the ARGB → YUYV conversion it writes.

/// Convert ARGB pixels (minifb `0x00RRGGBB`) to packed YUYV 4:2:2
/// (BT.601 limited range), the format most webcam consumers accept.
///
/// YUYV needs pixel pairs, so an odd width drops its trailing column.
pub(crate) fn argb_to_yuyv(pixels: &[u32], width: usize, height: usize) -> Vec<u8> {
    let width = width & !1;
    let mut out = Vec::with_capacity(width * height * 2);
    for y in 0..height {
        let row_start = y * width;
        let row = pixels.get(row_start..row_start + width).unwrap_or(&[]);
        for pair in row.chunks_exact(2) {
            let (y0, u0, v0) = pixel_yuv(pair[0]);
            let (y1, u1, v1) = pixel_yuv(pair[1]);
            out.extend_from_slice(&[
                y0,
                ((i32::from(u0) + i32::from(u1)) / 2) as u8,
                y1,
                ((i32::from(v0) + i32::from(v1)) / 2) as u8,
            ]);
        }
        // Short rows (pixels smaller than width × height) are padded with black.
        for _ in row.chunks_exact(2).len()..width / 2 {
            out.extend_from_slice(&[16, 128, 16, 128]);
        }
    }
    out
}

/// BT.601 limited-range YUV for one ARGB pixel.
fn pixel_yuv(pixel: u32) -> (u8, u8, u8) {
    let r = ((pixel >> 16) & 0xFF) as i32;
    let g = ((pixel >> 8) & 0xFF) as i32;
    let b = (pixel & 0xFF) as i32;
    let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
    let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
    let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
    (
        y.clamp(16, 235) as u8,
        u.clamp(16, 240) as u8,
        v.clamp(16, 240) as u8,
    )
}

#[cfg(target_os = "linux")]
mod device {
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};

    const V4L2_BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
    const V4L2_FIELD_NONE: u32 = 1;
    const V4L2_COLORSPACE_SMPTE170M: u32 = 1;
    const V4L2_PIX_FMT_YUYV: u32 = u32::from_le_bytes(*b"YUYV");

    #[repr(C)]
    #[derive(Default)]
    struct V4l2PixFormat {
        width: u32,
        height: u32,
        pixelformat: u32,
        field: u32,
        bytesperline: u32,
        sizeimage: u32,
        colorspace: u32,
        priv_: u32,
        flags: u32,
        ycbcr_enc: u32,
        quantization: u32,
        xfer_func: u32,
    }

    /// `struct v4l2_format`: a `type` followed by a 200-byte union whose first
    /// member is `v4l2_pix_format`.
    #[repr(C)]
    struct V4l2Format {
        type_: u32,
        pix: V4l2PixFormat,
        _raw: [u8; 200 - std::mem::size_of::<V4l2PixFormat>()],
    }

    /// `_IOC(dir, type, nr, size)` for the generic Linux ioctl encoding.
    const fn ioc(dir: u32, ty: u32, nr: u32, size: usize) -> libc::c_ulong {
        ((dir << 30) | (ty << 8) | nr | ((size as u32) << 16)) as libc::c_ulong
    }
    /// `VIDIOC_S_FMT` = `_IOWR('V', 5, struct v4l2_format)`.
    const VIDIOC_S_FMT: libc::c_ulong = ioc(3, b'V' as u32, 5, std::mem::size_of::<V4l2Format>());

    // Layout must match the kernel structs exactly (`v4l2_format` is `u32` + 200-byte union).
    const _: () = assert!(std::mem::size_of::<V4l2PixFormat>() == 48);
    const _: () = assert!(std::mem::size_of::<V4l2Format>() == 204);

    /// Writes decoded frames to a v4l2loopback device as YUYV.
    pub(crate) struct V4l2Sink {
        path: PathBuf,
        /// Device plus the currently configured size; reopened when it changes.
        device: Option<(File, u32, u32)>,
        failed: bool,
    }

    impl V4l2Sink {
        pub(crate) fn new(path: PathBuf) -> Self {
            Self {
                path,
                device: None,
                failed: false,
            }
        }

        pub(crate) fn write_argb(&mut self, pixels: &[u32], width: usize, height: usize) {
            if self.failed || width < 2 || height == 0 {
                return;
            }
            let (width, height) = (width as u32, height as u32);
            let needs_open =
                !matches!(&self.device, Some((_, w, h)) if *w == width && *h == height);
            if needs_open {
                match open_device(&self.path, width, height) {
                    Ok(device) => self.device = Some(device),
                    Err(error) => {
                        eprintln!("box-mirror: v4l2 sink {}: {error}", self.path.display());
                        self.failed = true;
                        return;
                    }
                }
            }
            if let Some((file, _, _)) = self.device.as_mut() {
                let frame = super::argb_to_yuyv(pixels, width as usize, height as usize);
                if let Err(error) = file.write_all(&frame) {
                    eprintln!(
                        "box-mirror: v4l2 sink {}: write frame: {error}",
                        self.path.display()
                    );
                    self.failed = true;
                    self.device = None;
                }
            }
        }
    }

    fn open_device(path: &Path, width: u32, height: u32) -> Result<(File, u32, u32), String> {
        let file = OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|error| format!("open: {error}"))?;
        let mut format = V4l2Format {
            type_: V4L2_BUF_TYPE_VIDEO_OUTPUT,
            pix: V4l2PixFormat {
                width,
                height,
                pixelformat: V4L2_PIX_FMT_YUYV,
                field: V4L2_FIELD_NONE,
                bytesperline: width * 2,
                sizeimage: width * height * 2,
                colorspace: V4L2_COLORSPACE_SMPTE170M,
                ..V4l2PixFormat::default()
            },
            _raw: [0; 200 - std::mem::size_of::<V4l2PixFormat>()],
        };
        // SAFETY: the fd is valid and the ioctl reads/writes a `v4l2_format` we own.
        let result = unsafe {
            libc::ioctl(
                file.as_raw_fd(),
                VIDIOC_S_FMT,
                &mut format as *mut V4l2Format,
            )
        };
        if result < 0 {
            return Err(format!(
                "VIDIOC_S_FMT {width}x{height}: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok((file, width, height))
    }
}

#[cfg(target_os = "linux")]
pub(crate) use device::V4l2Sink;
