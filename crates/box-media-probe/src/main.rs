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
