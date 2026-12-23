//! NDK media spike (migration Phase 3).
//!
//! Proves that the Rust agent can drive Android media without Java:
//! - `AAudio` input stream (mic capture) – the replacement for `AudioRecord`.
//! - `AMediaCodec` AAC encoder fed by raw buffers – the base for the
//!   `MediaCodec` replacement (screen video needs a surface, later step).
//!
//! Android-only. Push and run on the device:
//! `adb push box-media-probe /data/local/tmp/ && adb shell /data/local/tmp/box-media-probe`

#[cfg(not(target_os = "android"))]
fn main() {
    eprintln!("box-media-probe only runs on Android (NDK media spike)");
}

#[cfg(target_os = "android")]
fn main() {
    println!("AAudio: {}", ndk::aaudio_probe());
    println!("AMediaCodec: {}", ndk::codec_probe());
    println!("Video: {}", ndk::video_probe());
}

#[cfg(target_os = "android")]
mod ndk {
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr;

    #[repr(C)]
    struct AAudioStreamBuilder {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AAudioStream {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AMediaCodec {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AMediaFormat {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AImageReader {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct ANativeWindow {
        _private: [u8; 0],
    }
    #[repr(C)]
    #[derive(Default)]
    struct BufferInfo {
        offset: i32,
        size: i32,
        presentation_time_us: i64,
        flags: u32,
    }

    const AAUDIO_OK: i32 = 0;
    const AAUDIO_DIRECTION_INPUT: i32 = 1;
    const AAUDIO_FORMAT_PCM_I16: i32 = 1;
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    const AMEDIACODEC_CONFIGURE_FLAG_ENCODE: u32 = 1;

    #[link(name = "aaudio")]
    unsafe extern "C" {
        fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> i32;
        fn AAudioStreamBuilder_setDirection(builder: *mut AAudioStreamBuilder, direction: i32);
        fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
        fn AAudioStreamBuilder_setChannelCount(builder: *mut AAudioStreamBuilder, channels: i32);
        fn AAudioStreamBuilder_setSampleRate(builder: *mut AAudioStreamBuilder, rate: i32);
        fn AAudioStreamBuilder_setPerformanceMode(builder: *mut AAudioStreamBuilder, mode: i32);
        fn AAudioStreamBuilder_openStream(
            builder: *mut AAudioStreamBuilder,
            stream: *mut *mut AAudioStream,
        ) -> i32;
        fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> i32;
        fn AAudioStream_requestStart(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_read(
            stream: *mut AAudioStream,
            buffer: *mut c_void,
            frames: i32,
            timeout_nanos: i64,
        ) -> i32;
        fn AAudioStream_requestStop(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_close(stream: *mut AAudioStream) -> i32;
    }

    #[link(name = "EGL")]
    unsafe extern "C" {
        fn eglGetDisplay(display_id: *mut c_void) -> *mut c_void;
        fn eglInitialize(display: *mut c_void, major: *mut i32, minor: *mut i32) -> u32;
        fn eglChooseConfig(
            display: *mut c_void,
            attribs: *const i32,
            configs: *mut *mut c_void,
            config_size: i32,
            num_config: *mut i32,
        ) -> u32;
        fn eglCreateContext(
            display: *mut c_void,
            config: *mut c_void,
            share: *mut c_void,
            attribs: *const i32,
        ) -> *mut c_void;
        fn eglCreateWindowSurface(
            display: *mut c_void,
            config: *mut c_void,
            window: *mut ANativeWindow,
            attribs: *const i32,
        ) -> *mut c_void;
        fn eglMakeCurrent(
            display: *mut c_void,
            draw: *mut c_void,
            read: *mut c_void,
            context: *mut c_void,
        ) -> u32;
        fn eglSwapBuffers(display: *mut c_void, surface: *mut c_void) -> u32;
        fn eglGetError() -> i32;
        fn eglDestroySurface(display: *mut c_void, surface: *mut c_void) -> u32;
        fn eglDestroyContext(display: *mut c_void, context: *mut c_void) -> u32;
        fn eglTerminate(display: *mut c_void) -> u32;
    }

    #[link(name = "GLESv2")]
    unsafe extern "C" {
        fn glViewport(x: i32, y: i32, width: i32, height: i32);
        fn glClearColor(red: f32, green: f32, blue: f32, alpha: f32);
        fn glClear(mask: u32);
    }

    #[link(name = "mediandk")]
    unsafe extern "C" {
        fn AMediaCodec_createEncoderByType(mime: *const c_char) -> *mut AMediaCodec;
        fn AMediaCodec_configure(
            codec: *mut AMediaCodec,
            format: *const AMediaFormat,
            surface: *mut c_void,
            crypto: *mut c_void,
            flags: u32,
        ) -> i32;
        fn AMediaCodec_start(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_stop(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_delete(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_dequeueInputBuffer(codec: *mut AMediaCodec, timeout_us: i64) -> isize;
        fn AMediaCodec_getInputBuffer(
            codec: *mut AMediaCodec,
            index: usize,
            out_size: *mut usize,
        ) -> *mut u8;
        fn AMediaCodec_queueInputBuffer(
            codec: *mut AMediaCodec,
            index: usize,
            offset: usize,
            size: usize,
            time: u64,
            flags: u32,
        ) -> i32;
        fn AMediaCodec_dequeueOutputBuffer(
            codec: *mut AMediaCodec,
            info: *mut BufferInfo,
            timeout_us: i64,
        ) -> isize;
        fn AMediaCodec_getOutputFormat(codec: *mut AMediaCodec) -> *mut AMediaFormat;
        fn AMediaFormat_new() -> *mut AMediaFormat;
        fn AMediaFormat_setString(format: *mut AMediaFormat, key: *const c_char, value: *const c_char);
        fn AMediaFormat_setInt32(format: *mut AMediaFormat, key: *const c_char, value: i32);
        fn AMediaFormat_toString(format: *mut AMediaFormat) -> *const c_char;
        fn AMediaFormat_delete(format: *mut AMediaFormat);
        fn AMediaCodec_createInputSurface(
            codec: *mut AMediaCodec,
            surface: *mut *mut ANativeWindow,
        ) -> i32;
        fn AImageReader_new(
            width: i32,
            height: i32,
            format: i32,
            max_images: i32,
            reader: *mut *mut AImageReader,
        ) -> i32;
        fn AImageReader_getWindow(
            reader: *mut AImageReader,
            window: *mut *mut ANativeWindow,
        ) -> i32;
        fn AImageReader_delete(reader: *mut AImageReader);
    }

    const AIMAGE_FORMAT_RGBA_8888: i32 = 1;
    const COLOR_FORMAT_YUV420_PLANAR: i32 = 0x13;
    const COLOR_FORMAT_YUV420_SEMI_PLANAR: i32 = 0x15;
    const COLOR_FORMAT_SURFACE: i32 = 0x7f_0007_89;

    /// AImageReader + H.264 encoder: buffer input (real output) and surface input.
    pub fn video_probe() -> String {
        const WIDTH: i32 = 640;
        const HEIGHT: i32 = 480;
        let mut out = String::new();
        // SAFETY: every handle is null-checked and released before returning.
        unsafe {
            let mut reader: *mut AImageReader = ptr::null_mut();
            let mut code = AImageReader_new(WIDTH, HEIGHT, AIMAGE_FORMAT_RGBA_8888, 2, &mut reader);
            if code == 0 && !reader.is_null() {
                let mut window: *mut ANativeWindow = ptr::null_mut();
                code = AImageReader_getWindow(reader, &mut window);
                out.push_str(&format!(
                    "imageReader=ok window={} ",
                    !window.is_null()
                ));
                AImageReader_delete(reader);
            } else {
                out.push_str(&format!("imageReader failed code={code} "));
            }

            let mut encoded = None;
            for (label, color_format) in [
                ("planar", COLOR_FORMAT_YUV420_PLANAR),
                ("semiplanar", COLOR_FORMAT_YUV420_SEMI_PLANAR),
            ] {
                match encode_i420(WIDTH, HEIGHT, color_format) {
                    Ok(bytes) => {
                        encoded = Some(format!("encode[{label}]=ok bytes={bytes}"));
                        break;
                    }
                    Err(error) => out.push_str(&format!("encode[{label}]={error} ")),
                }
            }
            if let Some(encoded) = encoded {
                out.push_str(&encoded);
            }
            out.push(' ');
            out.push_str(&surface_probe(WIDTH, HEIGHT));
        }
        out
    }

    /// Configure an H.264 encoder, feed 3 I420 frames and read the output.
    unsafe fn encode_i420(width: i32, height: i32, color_format: i32) -> Result<usize, String> {
        // SAFETY: caller guarantees device handles; all pointers are checked.
        unsafe {
            let mime = c"video/avc";
            let codec = AMediaCodec_createEncoderByType(mime.as_ptr());
            if codec.is_null() {
                return Err("no h264 encoder".to_owned());
            }
            let format = AMediaFormat_new();
            AMediaFormat_setString(format, c"mime".as_ptr(), mime.as_ptr());
            AMediaFormat_setInt32(format, c"width".as_ptr(), width);
            AMediaFormat_setInt32(format, c"height".as_ptr(), height);
            AMediaFormat_setInt32(format, c"bitrate".as_ptr(), 2_000_000);
            AMediaFormat_setInt32(format, c"frame-rate".as_ptr(), 30);
            AMediaFormat_setInt32(format, c"i-frame-interval".as_ptr(), 1);
            AMediaFormat_setInt32(format, c"color-format".as_ptr(), color_format);
            let mut code = AMediaCodec_configure(
                codec,
                format,
                ptr::null_mut(),
                ptr::null_mut(),
                AMEDIACODEC_CONFIGURE_FLAG_ENCODE,
            );
            AMediaFormat_delete(format);
            if code != 0 {
                AMediaCodec_delete(codec);
                return Err(format!("configure={code}"));
            }
            code = AMediaCodec_start(codec);
            if code != 0 {
                AMediaCodec_delete(codec);
                return Err(format!("start={code}"));
            }

            let frame_len = (width * height) as usize;
            let yuv_len = frame_len * 3 / 2;
            let mut queued = 0;
            for frame in 0..3u64 {
                let index = AMediaCodec_dequeueInputBuffer(codec, 1_000_000);
                if index < 0 {
                    break;
                }
                let mut size = 0usize;
                let buf = AMediaCodec_getInputBuffer(codec, index as usize, &mut size);
                if buf.is_null() || size < yuv_len {
                    break;
                }
                for y in 0..frame_len {
                    *buf.add(y) = ((y + frame as usize * 7) % 220 + 16) as u8;
                }
                ptr::write_bytes(buf.add(frame_len), 128, frame_len / 2);
                AMediaCodec_queueInputBuffer(
                    codec,
                    index as usize,
                    0,
                    yuv_len,
                    frame * 33_333,
                    0,
                );
                queued += 1;
            }

            let mut info = BufferInfo::default();
            let mut total = 0usize;
            for _ in 0..20 {
                let index = AMediaCodec_dequeueOutputBuffer(codec, &mut info, 1_000_000);
                if index >= 0 {
                    total += info.size as usize;
                    if info.flags & 4 != 0 {
                        break;
                    }
                } else if index != -2 && index != -3 {
                    break;
                }
            }
            AMediaCodec_stop(codec);
            AMediaCodec_delete(codec);
            if queued == 0 {
                return Err("no input buffer accepted".to_owned());
            }
            if total == 0 {
                return Err(format!("no output after {queued} frames"));
            }
            Ok(total)
        }
    }

    /// Render RGBA frames into the encoder input surface and read H.264 out.
    unsafe fn surface_probe(width: i32, height: i32) -> String {
        // SAFETY: handles are checked and released; the locked buffer is only
        // written within its reported stride/height.
        unsafe {
            let mime = c"video/avc";
            let codec = AMediaCodec_createEncoderByType(mime.as_ptr());
            if codec.is_null() {
                return "surface=no encoder".to_owned();
            }
            let format = AMediaFormat_new();
            AMediaFormat_setString(format, c"mime".as_ptr(), mime.as_ptr());
            AMediaFormat_setInt32(format, c"width".as_ptr(), width);
            AMediaFormat_setInt32(format, c"height".as_ptr(), height);
            AMediaFormat_setInt32(format, c"bitrate".as_ptr(), 2_000_000);
            AMediaFormat_setInt32(format, c"frame-rate".as_ptr(), 30);
            AMediaFormat_setInt32(format, c"i-frame-interval".as_ptr(), 1);
            AMediaFormat_setInt32(format, c"color-format".as_ptr(), COLOR_FORMAT_SURFACE);
            let mut code = AMediaCodec_configure(
                codec,
                format,
                ptr::null_mut(),
                ptr::null_mut(),
                AMEDIACODEC_CONFIGURE_FLAG_ENCODE,
            );
            AMediaFormat_delete(format);
            if code != 0 {
                AMediaCodec_delete(codec);
                return format!("surface=configure failed code={code}");
            }
            let mut window: *mut ANativeWindow = ptr::null_mut();
            code = AMediaCodec_createInputSurface(codec, &mut window);
            if code != 0 || window.is_null() {
                AMediaCodec_delete(codec);
                return format!("surface=createInputSurface code={code}");
            }
            code = AMediaCodec_start(codec);
            if code != 0 {
                AMediaCodec_delete(codec);
                return format!("surface=start code={code}");
            }
            // EGL context on the codec input surface: the production path
            // (VirtualDisplay renders on the GPU, not through CPU locks).
            let display = eglGetDisplay(ptr::null_mut());
            let mut major = 0;
            let mut minor = 0;
            let mut egl_code = if display.is_null() || eglInitialize(display, &mut major, &mut minor) == 0 {
                -1
            } else {
                0
            };
            let attribs = [
                0x3033, 0x0004, // EGL_SURFACE_TYPE, EGL_WINDOW_BIT
                0x3040, 0x0004, // EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT
                0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, // RGBA sizes
                0x3038,
            ];
            let mut config: *mut c_void = ptr::null_mut();
            let mut num_config = 0;
            if egl_code == 0
                && eglChooseConfig(display, attribs.as_ptr(), &mut config, 1, &mut num_config) == 0
            {
                egl_code = -2;
            }
            let context_attribs = [0x3098, 2, 0x3038]; // client version 2
            let context = if egl_code == 0 {
                eglCreateContext(display, config, ptr::null_mut(), context_attribs.as_ptr())
            } else {
                ptr::null_mut()
            };
            let egl_surface = if !context.is_null() {
                eglCreateWindowSurface(display, config, window, ptr::null())
            } else {
                ptr::null_mut()
            };
            if egl_surface.is_null()
                || eglMakeCurrent(display, egl_surface, egl_surface, context) == 0
            {
                egl_code = -3;
            }

            let mut posted = 0;
            if egl_code == 0 {
                glViewport(0, 0, width, height);
                for frame in 0..10u32 {
                    glClearColor(
                        (frame % 10) as f32 / 10.0,
                        (frame % 7) as f32 / 7.0,
                        (frame % 5) as f32 / 5.0,
                        1.0,
                    );
                    glClear(0x4000); // GL_COLOR_BUFFER_BIT
                    if eglSwapBuffers(display, egl_surface) == 0 {
                        break;
                    }
                    posted += 1;
                }
            }
            let egl_error = eglGetError();
            if !egl_surface.is_null() {
                eglDestroySurface(display, egl_surface);
            }
            if !context.is_null() {
                eglDestroyContext(display, context);
            }
            if !display.is_null() {
                eglTerminate(display);
            }

            let mut info = BufferInfo::default();
            let mut total = 0usize;
            for _ in 0..30 {
                let index = AMediaCodec_dequeueOutputBuffer(codec, &mut info, 1_000_000);
                if index >= 0 {
                    total += info.size as usize;
                    if info.flags & 4 != 0 {
                        break;
                    }
                } else if index != -2 && index != -3 {
                    break;
                }
            }
            AMediaCodec_stop(codec);
            AMediaCodec_delete(codec);
            format!(
                "surface=egl code={egl_code} err=0x{egl_error:x} frames={posted}/10 h264_bytes={total}"
            )
        }
    }

    /// Open an AAudio input stream, read one buffer, report the result.
    pub fn aaudio_probe() -> String {
        // SAFETY: every pointer is checked for null before use and the stream
        // is always closed on the way out.
        unsafe {
            let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
            let mut code = AAudio_createStreamBuilder(&mut builder);
            if code != AAUDIO_OK || builder.is_null() {
                return format!("createStreamBuilder failed code={code}");
            }
            AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_INPUT);
            AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_I16);
            AAudioStreamBuilder_setChannelCount(builder, 1);
            AAudioStreamBuilder_setSampleRate(builder, 48_000);
            AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
            let mut stream: *mut AAudioStream = ptr::null_mut();
            code = AAudioStreamBuilder_openStream(builder, &mut stream);
            AAudioStreamBuilder_delete(builder);
            if code != AAUDIO_OK || stream.is_null() {
                return format!("openStream failed code={code}");
            }
            let mut out = String::new();
            code = AAudioStream_requestStart(stream);
            if code != AAUDIO_OK {
                out = format!("requestStart failed code={code}");
            } else {
                let mut pcm = [0i16; 480];
                let frames = AAudioStream_read(
                    stream,
                    pcm.as_mut_ptr().cast::<c_void>(),
                    pcm.len() as i32,
                    500_000_000,
                );
                out = format!("read frames={frames} (of {})", pcm.len());
                AAudioStream_requestStop(stream);
            }
            AAudioStream_close(stream);
            out
        }
    }

    /// Create an AAC encoder, feed silence, report the first output buffer.
    pub fn codec_probe() -> String {
        // SAFETY: handles are checked and released; buffers are only written
        // through the size returned by the codec.
        unsafe {
            let mime = c"audio/mp4a-latm";
            let codec = AMediaCodec_createEncoderByType(mime.as_ptr());
            if codec.is_null() {
                return "createEncoderByType(audio/mp4a-latm) returned null".to_owned();
            }
            let format = AMediaFormat_new();
            AMediaFormat_setString(format, c"mime".as_ptr(), mime.as_ptr());
            AMediaFormat_setInt32(format, c"sample-rate".as_ptr(), 48_000);
            AMediaFormat_setInt32(format, c"channel-count".as_ptr(), 1);
            AMediaFormat_setInt32(format, c"bitrate".as_ptr(), 64_000);
            let mut code = AMediaCodec_configure(
                codec,
                format,
                ptr::null_mut(),
                ptr::null_mut(),
                AMEDIACODEC_CONFIGURE_FLAG_ENCODE,
            );
            AMediaFormat_delete(format);
            if code != 0 {
                AMediaCodec_delete(codec);
                return format!("configure failed code={code}");
            }
            code = AMediaCodec_start(codec);
            if code != 0 {
                AMediaCodec_delete(codec);
                return format!("start failed code={code}");
            }

            let input = AMediaCodec_dequeueInputBuffer(codec, 1_000_000);
            let mut out = String::new();
            if input >= 0 {
                let mut size = 0usize;
                let buf = AMediaCodec_getInputBuffer(codec, input as usize, &mut size);
                if !buf.is_null() && size > 0 {
                    ptr::write_bytes(buf, 0, size);
                    AMediaCodec_queueInputBuffer(
                        codec,
                        input as usize,
                        0,
                        size,
                        0,
                        0,
                    );
                }
            } else {
                out = format!("dequeueInputBuffer={input}; ");
            }

            let mut info = BufferInfo::default();
            let output = AMediaCodec_dequeueOutputBuffer(codec, &mut info, 1_000_000);
            let format = AMediaCodec_getOutputFormat(codec);
            if !format.is_null() {
                let text = CStr::from_ptr(AMediaFormat_toString(format)).to_string_lossy();
                out.push_str(&format!("outputFormat={text}; "));
                AMediaFormat_delete(format);
            }
            out.push_str(&format!(
                "output={output} size={} flags=0x{:x}",
                info.size, info.flags
            ));
            AMediaCodec_stop(codec);
            AMediaCodec_delete(codec);
            out
        }
    }
}
