//! Device-side Rust core compiled to `libremote_server.so` (`aarch64-linux-android`).

use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use box_proto::{
    ControlMsg, DisplayPowerMode, FrameFormat, MAX_FRAME_SIZE, MouseAction, ProtoError, TouchAction,
};

mod ui_walk;
mod frame_encode;
#[cfg(target_os = "android")]
mod display;
mod shell;
mod uhid;
#[cfg(target_os = "android")]
pub mod jni_input;

pub trait ControlHandler {
    fn set_display_power(&mut self, mode: DisplayPowerMode) -> Result<(), String>;
    fn set_clipboard(&mut self, text: &str, paste: bool) -> Result<(), String>;
    fn get_clipboard(&mut self) -> Result<String, String>;
    fn inject_touch(&mut self, action: TouchAction, pointer_id: u64, x: i32, y: i32) -> Result<(), String>;
    fn inject_key(&mut self, keycode: i32) -> Result<(), String>;
    fn inject_key_meta(&mut self, keycode: i32, metastate: i32) -> Result<(), String>;
    fn inject_scroll(&mut self, x: i32, y: i32, hscroll: i32, vscroll: i32) -> Result<(), String>;
    fn inject_mouse(&mut self, action: MouseAction, buttons: u32, x: i32, y: i32) -> Result<(), String>;
    fn get_ui_tree(&mut self) -> Result<String, String>;
    fn get_ui_tree_bin(&mut self) -> Result<Vec<u8>, String>;
    fn get_ui_snapshot(&mut self, _refresh: bool) -> Result<Vec<u8>, String> {
        let mut result = vec![0, 0];
        result.extend(self.get_ui_tree_bin()?);
        Ok(result)
    }
    /// Answer a `GetUiDelta`: either `UiDelta` (encoded [`box_proto::BoxLensDelta`])
    /// or `UiSnapshot` for a full resync when the base is unknown.
    fn get_ui_delta(&mut self, _base_seq: u64) -> Result<ControlMsg, String> {
        Err("UI deltas are not supported by this agent".to_owned())
    }
    /// Encoded [`box_proto::BoxLensEvent`] journal after `since`.
    fn get_ui_events(&mut self, _since: u64) -> Result<Vec<u8>, String> {
        Err("UI events are not supported by this agent".to_owned())
    }
    fn exec_shell(&mut self, cmd: &str) -> Result<String, String>;
    fn list_displays(&mut self) -> Result<Vec<box_proto::DisplayDescriptor>, String> {
        Err("display listing is not supported by this agent".to_owned())
    }
    fn create_uhid(&mut self, _kind: box_proto::HidDeviceKind) -> Result<(), String> {
        Err("UHID input is not supported by this agent".to_owned())
    }
    fn destroy_uhid(&mut self, _kind: box_proto::HidDeviceKind) -> Result<(), String> {
        Err("UHID input is not supported by this agent".to_owned())
    }
    fn uhid_input(
        &mut self,
        _kind: box_proto::HidDeviceKind,
        _report: &[u8],
    ) -> Result<(), String> {
        Err("UHID input is not supported by this agent".to_owned())
    }
    /// Select the audio capture source (microphone or playback) before the audio socket connects.
    fn set_audio_config(
        &mut self,
        _direction: box_proto::AudioDirection,
        _codec: box_proto::AudioCodec,
        _sample_rate: u32,
        _channels: u8,
    ) -> Result<(), String> {
        Err("audio configuration is not supported by this agent".to_owned())
    }
    /// Resolve an installed app to its package name (`?` prefix matches the app name).
    fn resolve_app(&mut self, _name: &str) -> Result<String, String> {
        Err("app resolution is not supported by this agent".to_owned())
    }
    /// Signal user activity so the device screen does not time out.
    fn keep_active(&mut self) -> Result<(), String> {
        Err("keep-active is not supported by this agent".to_owned())
    }
    /// Type text on the device as key events (`--legacy-paste`).
    fn inject_text(&mut self, _text: &str) -> Result<(), String> {
        Err("text injection is not supported by this agent".to_owned())
    }
    fn find_ui_node(&mut self, query: &str) -> Result<String, String>;
    /// Act on the first node matching a selector; returns `(performed, node JSON)`.
    fn perform_ui_node(&mut self, _query: &str, _action: u32, _text: &str) -> Result<(bool, String), String> {
        Err("UI actions are not supported by this agent".to_owned())
    }
    fn get_frame(&mut self, max_size: u16, format: FrameFormat, quality: u8) -> Result<(u16, u16, Vec<u8>), String>;
}

/// Bounded snapshot cache used to answer `GetUiDelta` from a previous seq.
///
/// The JNI handler stores every snapshot it serves; a delta request whose
/// base is still cached returns a splice delta instead of the full tree.
#[derive(Debug)]
pub struct UiDeltaCache {
    entries: std::collections::VecDeque<(u64, box_proto::BoxLensSnapshot)>,
    capacity: usize,
    seq: u64,
}

impl UiDeltaCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: std::collections::VecDeque::new(),
            capacity: capacity.max(1),
            seq: 0,
        }
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Store a snapshot and return its new sequence number.
    pub fn store(&mut self, snapshot: box_proto::BoxLensSnapshot) -> u64 {
        self.seq += 1;
        self.entries.push_back((self.seq, snapshot));
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
        self.seq
    }

    /// Store a snapshot under an explicit sequence (the host owns the counter).
    pub fn store_at(&mut self, seq: u64, snapshot: box_proto::BoxLensSnapshot) {
        self.seq = self.seq.max(seq);
        self.entries.push_back((seq, snapshot));
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
    }

    /// Delta from `base_seq` to `current`, returning `(delta, next_seq)`.
    ///
    /// The next sequence is always `base_seq + 1`, matching the host mirror's
    /// counter, and the current snapshot is cached under it so the next request
    /// can continue incrementally.
    pub fn delta_since(
        &mut self,
        base_seq: u64,
        current: box_proto::BoxLensSnapshot,
    ) -> Option<box_proto::BoxLensDelta> {
        let (_, base) = self.entries.iter().find(|(seq, _)| *seq == base_seq)?;
        let next = base_seq + 1;
        let delta = box_proto::box_lens_delta_between(base, &current, base_seq, next);
        self.store_at(next, current);
        Some(delta)
    }
}

/// Bounded accessibility-event journal used for event-driven mirror updates.
#[derive(Debug)]
pub struct UiEventBuffer {
    entries: std::collections::VecDeque<box_proto::BoxLensEvent>,
    capacity: usize,
    seq: u64,
}

impl UiEventBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: std::collections::VecDeque::new(),
            capacity: capacity.max(1),
            seq: 0,
        }
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Record an event and return its sequence number.
    pub fn push(
        &mut self,
        event_type: u32,
        window_id: i32,
        package: &str,
        class: &str,
        text: &str,
    ) -> u64 {
        self.seq += 1;
        self.entries.push_back(box_proto::BoxLensEvent {
            seq: self.seq,
            event_type,
            window_id,
            package: package.to_owned(),
            class: class.to_owned(),
            text: text.to_owned(),
        });
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
        self.seq
    }

    /// Events newer than `since`.
    pub fn since(&self, since: u64) -> Vec<box_proto::BoxLensEvent> {
        self.entries
            .iter()
            .filter(|event| event.seq > since)
            .cloned()
            .collect()
    }
}

/// Read a single `P5RM` length-prefixed frame from a stream.
pub fn read_frame(stream: &mut impl Read) -> Result<ControlMsg, ProtoError> {
    let mut hdr = [0u8; 8];
    stream.read_exact(&mut hdr).map_err(|_| ProtoError::Truncated)?;
    if hdr[0..4] != box_proto::MAGIC {
        return Err(ProtoError::InvalidMagic);
    }
    let body_len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    if body_len == 0 {
        return Err(ProtoError::Truncated);
    }
    if body_len > MAX_FRAME_SIZE {
        return Err(ProtoError::Oversized(body_len));
    }
    let mut frame = Vec::with_capacity(8 + body_len);
    frame.extend_from_slice(&hdr);
    let mut body = vec![0u8; body_len];
    stream.read_exact(&mut body).map_err(|_| ProtoError::Truncated)?;
    frame.extend_from_slice(&body);
    ControlMsg::decode_frame(&frame)
}

/// Write a `ControlMsg` frame to a stream.
pub fn write_frame(stream: &mut impl Write, msg: &ControlMsg) -> io::Result<()> {
    let frame = msg
        .encode_frame()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    stream.write_all(&frame)?;
    stream.flush()
}

/// Dispatch a single `ControlMsg` against `handler`.
/// Returns `(optional_reply, should_shutdown)`.
pub fn dispatch_control_msg(
    msg: ControlMsg,
    handler: &mut impl ControlHandler,
) -> Result<(Option<ControlMsg>, bool), String> {
    match msg {
        ControlMsg::Ping(seq) => Ok((Some(ControlMsg::Pong(seq)), false)),
        ControlMsg::Pong(_) => Ok((None, false)),
        ControlMsg::SetDisplayPower(mode) => {
            handler.set_display_power(mode)?;
            Ok((Some(ControlMsg::Pong(0)), false))
        }
        ControlMsg::SetClipboard { text, paste } => {
            handler.set_clipboard(&text, paste)?;
            Ok((Some(ControlMsg::Pong(0)), false))
        }
        ControlMsg::InjectTouch {
            action,
            pointer_id,
            x,
            y,
        } => {
            handler.inject_touch(action, pointer_id, x, y)?;
            Ok((Some(ControlMsg::Pong(0)), false))
        }
        ControlMsg::InjectKey { keycode } => {
            handler.inject_key(keycode)?;
            Ok((Some(ControlMsg::Pong(0)), false))
        }
        ControlMsg::GetUiTree => {
            let json = handler.get_ui_tree()?;
            Ok((Some(ControlMsg::UiTreeData(json)), false))
        }
        ControlMsg::GetUiTreeBin => {
            let bytes = handler.get_ui_tree_bin()?;
            Ok((Some(ControlMsg::UiTreeBin(bytes)), false))
        }
        ControlMsg::GetUiSnapshot { refresh } => {
            let bytes = handler.get_ui_snapshot(refresh)?;
            Ok((Some(ControlMsg::UiSnapshot(bytes)), false))
        }
        ControlMsg::GetUiDelta { base_seq } => {
            let reply = handler.get_ui_delta(base_seq)?;
            Ok((Some(reply), false))
        }
        ControlMsg::GetUiEvents { since } => {
            let bytes = handler.get_ui_events(since)?;
            Ok((Some(ControlMsg::UiEvents(bytes)), false))
        }
        ControlMsg::GetClipboard => {
            let text = handler.get_clipboard()?;
            Ok((Some(ControlMsg::DeviceClipboard { seq: 0, text }), false))
        }
        ControlMsg::ExecShell { cmd } => {
            let output = handler.exec_shell(&cmd)?;
            Ok((Some(ControlMsg::ShellOutput { output }), false))
        }
        ControlMsg::ListDisplays => {
            let displays = handler.list_displays()?;
            Ok((Some(ControlMsg::DisplayList(displays)), false))
        }
        ControlMsg::FindUiNode { query } => {
            let json = handler.find_ui_node(&query)?;
            Ok((Some(ControlMsg::UiTreeData(json)), false))
        }
        ControlMsg::UiPerform { query, action, text } => {
            let (ok, node) = handler.perform_ui_node(&query, action, &text)?;
            Ok((Some(ControlMsg::UiPerformed { ok, node }), false))
        }
        ControlMsg::InjectTouchFast {
            action,
            pointer_id,
            x,
            y,
        } => {
            let _ = handler.inject_touch(action, pointer_id, x, y);
            Ok((None, false))
        }
        ControlMsg::InjectKeyFast { keycode } => {
            let _ = handler.inject_key(keycode);
            Ok((None, false))
        }
        ControlMsg::InjectScroll {
            x,
            y,
            hscroll,
            vscroll,
        } => {
            let _ = handler.inject_scroll(x, y, hscroll, vscroll);
            Ok((None, false))
        }
        ControlMsg::InjectKeyMeta { keycode, metastate } => {
            let _ = handler.inject_key_meta(keycode, metastate);
            Ok((None, false))
        }
        ControlMsg::GetFrame {
            max_size,
            format,
            quality,
        } => {
            let (width, height, data) = handler.get_frame(max_size, format, quality)?;
            Ok((
                Some(ControlMsg::FrameData {
                    width,
                    height,
                    format,
                    data,
                }),
                false,
            ))
        }
        ControlMsg::InjectMouse {
            action,
            buttons,
            x,
            y,
        } => {
            let _ = handler.inject_mouse(action, buttons, x, y);
            Ok((None, false))
        }
        ControlMsg::UhidCreate { kind } => {
            handler.create_uhid(kind)?;
            Ok((Some(ControlMsg::Pong(0)), false))
        }
        ControlMsg::UhidDestroy { kind } => {
            handler.destroy_uhid(kind)?;
            Ok((Some(ControlMsg::Pong(0)), false))
        }
        ControlMsg::UhidInput { kind, report } => {
            let _ = handler.uhid_input(kind, &report);
            Ok((None, false))
        }
        ControlMsg::AudioConfig {
            direction,
            codec,
            sample_rate,
            channels,
        } => {
            handler.set_audio_config(direction, codec, sample_rate, channels)?;
            Ok((Some(ControlMsg::Pong(0)), false))
        }
        ControlMsg::ResolveApp { name } => {
            let package = handler.resolve_app(&name)?;
            Ok((Some(ControlMsg::AppResolved { package }), false))
        }
        ControlMsg::KeepActive => {
            let _ = handler.keep_active();
            Ok((None, false))
        }
        ControlMsg::InjectText { text } => {
            let _ = handler.inject_text(&text);
            Ok((None, false))
        }
        ControlMsg::UiTreeData(_)
        | ControlMsg::UiTreeBin(_)
        | ControlMsg::UiSnapshot(_)
        | ControlMsg::UiDelta(_)
        | ControlMsg::UiEvents(_)
        | ControlMsg::UiPerformed { .. }
        | ControlMsg::DisplayList(_)
        | ControlMsg::OperationError(_)
        | ControlMsg::ShellOutput { .. }
        | ControlMsg::FrameData { .. }
        | ControlMsg::AppResolved { .. }
        | ControlMsg::DeviceClipboard { .. } => Ok((None, false)),
        ControlMsg::Shutdown => Ok((Some(ControlMsg::Pong(u64::MAX)), true)),
    }
}

/// Process a single control client stream until `Shutdown` or EOF.
/// Returns `true` if `Shutdown` was requested.
pub fn serve_client(
    stream: &mut (impl Read + Write),
    handler: &mut impl ControlHandler,
) -> io::Result<bool> {
    loop {
        let msg = match read_frame(stream) {
            Ok(m) => m,
            Err(ProtoError::Truncated) => return Ok(false),
            Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
        };
        let should_reply = needs_reply(&msg);
        let (reply, shutdown) = match dispatch_control_msg(msg, handler) {
            Ok(result) => result,
            Err(error) if should_reply => (Some(ControlMsg::OperationError(error)), false),
            Err(_) => (None, false),
        };
        if let Some(r) = reply {
            write_frame(stream, &r)?;
        }
        if shutdown {
            return Ok(true);
        }
    }
}

fn needs_reply(msg: &ControlMsg) -> bool {
    !matches!(
        msg,
        ControlMsg::Pong(_)
            | ControlMsg::InjectTouchFast { .. }
            | ControlMsg::InjectKeyFast { .. }
            | ControlMsg::InjectScroll { .. }
            | ControlMsg::InjectKeyMeta { .. }
            | ControlMsg::InjectMouse { .. }
            | ControlMsg::UhidInput { .. }
            | ControlMsg::UiTreeData(_)
            | ControlMsg::UiTreeBin(_)
            | ControlMsg::UiSnapshot(_)
            | ControlMsg::UiPerformed { .. }
            | ControlMsg::DisplayList(_)
            | ControlMsg::OperationError(_)
            | ControlMsg::ShellOutput { .. }
            | ControlMsg::FrameData { .. }
            | ControlMsg::AppResolved { .. }
            | ControlMsg::KeepActive
            | ControlMsg::InjectText { .. }
            | ControlMsg::DeviceClipboard { .. }
    )
}

/// Serve multiple concurrent control clients while running `handler` exclusively on the caller's thread (JNI-safe).
pub fn serve_incoming_multiplexed<S, I>(incoming: I, handler: &mut impl ControlHandler)
where
    S: Read + Write + Send + 'static,
    I: Iterator<Item = io::Result<S>> + Send + 'static,
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    type Req = (ControlMsg, Option<mpsc::SyncSender<Result<ControlMsg, String>>>);
    let (tx, rx) = mpsc::sync_channel::<Req>(256);
    let active_clients = std::sync::Arc::new(AtomicUsize::new(0));

    let _ = thread::Builder::new().name("box-accept".into()).spawn(move || {
        for item in incoming {
            let Ok(mut sock) = item else {
                continue;
            };
            if active_clients.load(Ordering::Acquire) >= 32 {
                continue;
            }
            active_clients.fetch_add(1, Ordering::AcqRel);
            let active_bg = std::sync::Arc::clone(&active_clients);
            let tx_client = tx.clone();
            if thread::Builder::new()
                .name("box-client".into())
                .spawn(move || {
                    struct ClientGuard(std::sync::Arc<AtomicUsize>);
                    impl Drop for ClientGuard {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    let _guard = ClientGuard(active_bg);
                    while let Ok(msg) = read_frame(&mut sock) {
                        if needs_reply(&msg) {
                            let (rtx, rrx) = mpsc::sync_channel(1);
                            if tx_client.send((msg, Some(rtx))).is_err() {
                                break;
                            }
                            match rrx.recv() {
                                Ok(Ok(reply)) => {
                                    if write_frame(&mut sock, &reply).is_err() {
                                        break;
                                    }
                                    if matches!(reply, ControlMsg::Pong(u64::MAX)) {
                                        break;
                                    }
                                }
                                _ => break,
                            }
                        } else if tx_client.try_send((msg, None)).is_err() {
                            // Drop fire-and-forget input if handler queue is saturated.
                        }
                    }
                })
                .is_err()
            {
                active_clients.fetch_sub(1, Ordering::AcqRel);
            }
        }
    });

    while let Ok((msg, reply_tx)) = rx.recv() {
        let res = dispatch_control_msg(msg, handler);
        match res {
            Ok((reply, shutdown)) => {
                if let Some(rtx) = reply_tx {
                    let _ = rtx.send(reply.ok_or_else(|| "missing reply".to_owned()));
                }
                if shutdown {
                    break;
                }
            }
            Err(e) => {
                if let Some(rtx) = reply_tx {
                    let _ = rtx.send(Ok(ControlMsg::OperationError(e)));
                }
            }
        }
    }
}

pub fn serve_tcp_once(addr: &str, handler: &mut impl ControlHandler) -> io::Result<bool> {
    let listener = TcpListener::bind(addr)?;
    let (mut sock, _) = listener.accept()?;
    serve_client(&mut sock, handler)
}

#[cfg(target_os = "android")]
mod android_bridge {
    use super::*;
    use crate::ui_walk::{self, RawNodeProps, Selector, UiFacade};
    use jni::JNIEnv;
    use jni::objects::{JByteArray, JClass, GlobalRef, JLongArray, JObject, JStaticMethodID, JString, JValue};
    use jni::signature::{Primitive, ReturnType};
    use jni::sys::{jboolean, jint, jlong};
    use box_proto::{AudioPacket, VideoPacket};
    use std::os::android::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
    use std::sync::Mutex;

    static VIDEO_STREAM: Mutex<Option<UnixStream>> = Mutex::new(None);
    static AUDIO_STREAM: Mutex<Option<UnixStream>> = Mutex::new(None);
    /// Selected audio capture direction (`AudioDirection as u8`); mic (uplink) by default.
    static AUDIO_DIRECTION: std::sync::atomic::AtomicU8 =
        std::sync::atomic::AtomicU8::new(box_proto::AudioDirection::Uplink as u8);

    #[repr(C)]
    struct ANativeWindow {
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
    struct NdkBufferInfo {
        offset: i32,
        size: i32,
        presentation_time_us: i64,
        flags: u32,
    }
    enum VideoTarget {
        Display(GlobalRef),
        NewVirtualDisplay,
        Camera,
    }

    enum VideoTargetRequest {
        Display {
            display_id: i32,
            phys_width: i32,
            phys_height: i32,
            layer_stack: i32,
        },
        NewVirtualDisplay {
            dpi: i32,
        },
        Camera {
            facing: String,
        },
    }

    struct NdkVideo {
        codec: *mut AMediaCodec,
        width: i32,
        height: i32,
        target: VideoTarget,
        config_key: String,
        started: Option<std::time::Instant>,
    }
    // The codec is only touched while holding NDK_VIDEO.
    unsafe impl Send for NdkVideo {}
    static NDK_VIDEO: Mutex<Option<NdkVideo>> = Mutex::new(None);

    const COLOR_FORMAT_SURFACE: i32 = 0x7f_0007_89;
    const CONFIGURE_FLAG_ENCODE: u32 = 1;

    #[repr(C)]
    struct AImageReader {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AImage {
        _private: [u8; 0],
    }
    const AIMAGE_FORMAT_RGBA_8888: i32 = 1;

    #[link(name = "mediandk")]
    unsafe extern "C" {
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
        fn AImageReader_acquireLatestImage(
            reader: *mut AImageReader,
            image: *mut *mut AImage,
        ) -> i32;
        fn AImageReader_delete(reader: *mut AImageReader);
        fn AImage_getWidth(image: *mut AImage, width: *mut i32) -> i32;
        fn AImage_getHeight(image: *mut AImage, height: *mut i32) -> i32;
        fn AImage_getPlaneData(
            image: *mut AImage,
            plane: i32,
            data: *mut *mut u8,
            data_length: *mut usize,
        ) -> i32;
        fn AImage_getPlaneRowStride(image: *mut AImage, plane: i32, row_stride: *mut i32) -> i32;
        fn AImage_delete(image: *mut AImage);
    }

    #[derive(Default)]
    struct SharedFrame {
        data: Mutex<Vec<u8>>,
        width: std::sync::atomic::AtomicI32,
        height: std::sync::atomic::AtomicI32,
    }

    struct FrameReader {
        reader: *mut AImageReader,
        running: std::sync::Arc<std::sync::atomic::AtomicBool>,
        shared: std::sync::Arc<SharedFrame>,
        thread: thread::JoinHandle<()>,
        display: GlobalRef,
        phys_width: i32,
        phys_height: i32,
    }
    // The reader pointer is only touched after the worker is joined.
    unsafe impl Send for FrameReader {}
    static FRAME_READER: Mutex<Option<FrameReader>> = Mutex::new(None);

    fn stop_frame_reader(env: &mut JNIEnv<'_>) -> Result<(), String> {
        let frame = FRAME_READER
            .lock()
            .map_err(|error| error.to_string())?
            .take();
        if let Some(frame) = frame {
            frame.running.store(false, std::sync::atomic::Ordering::Release);
            let _ = frame.thread.join();
            // SAFETY: the worker is joined, nobody else uses the reader.
            unsafe { AImageReader_delete(frame.reader) };
            let _ = crate::display::destroy(env, frame.display.as_obj());
        }
        Ok(())
    }

    /// (Re)create the warm screenshot reader and its VirtualDisplay when the
    /// logical display size changed. Rust owns both objects.
    fn ensure_warm_frame_reader(env: &mut JNIEnv<'_>) -> Result<(), String> {
        let (phys_width, phys_height) = crate::display::logical_size(env);
        {
            let guard = FRAME_READER.lock().map_err(|error| error.to_string())?;
            if let Some(frame) = guard.as_ref()
                && frame.phys_width == phys_width
                && frame.phys_height == phys_height
            {
                return Ok(());
            }
        }
        stop_frame_reader(env)?;
        let (width, height) =
            box_proto::scale_image_for_max_size(phys_width as u16, phys_height as u16, 720)
                .map_err(|error| error.to_string())?;

        // SAFETY: the reader is owned by FRAME_READER once stored.
        unsafe {
            let mut reader: *mut AImageReader = std::ptr::null_mut();
            if AImageReader_new(
                i32::from(width),
                i32::from(height),
                AIMAGE_FORMAT_RGBA_8888,
                3,
                &mut reader,
            ) != 0
                || reader.is_null()
            {
                return Err("AImageReader_new failed".to_owned());
            }
            let mut window: *mut ANativeWindow = std::ptr::null_mut();
            if AImageReader_getWindow(reader, &mut window) != 0 || window.is_null() {
                AImageReader_delete(reader);
                return Err("AImageReader_getWindow failed".to_owned());
            }
            let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let shared = std::sync::Arc::new(SharedFrame::default());
            let thread_running = std::sync::Arc::clone(&running);
            let thread_shared = std::sync::Arc::clone(&shared);
            let reader_addr = reader as usize;
            let thread = thread::Builder::new()
                .name("box-frame-ndk".into())
                .spawn(move || {
                    let reader = reader_addr as *mut AImageReader;
                    while thread_running.load(std::sync::atomic::Ordering::Acquire) {
                        let mut image: *mut AImage = std::ptr::null_mut();
                        // SAFETY: the reader outlives the thread (joined before delete).
                        let code = unsafe { AImageReader_acquireLatestImage(reader, &mut image) };
                        if code != 0 || image.is_null() {
                            thread::sleep(std::time::Duration::from_millis(20));
                            continue;
                        }
                        let mut frame_width = 0;
                        let mut frame_height = 0;
                        let mut data: *mut u8 = std::ptr::null_mut();
                        let mut length = 0usize;
                        let mut row_stride = 0i32;
                        unsafe {
                            AImage_getWidth(image, &mut frame_width);
                            AImage_getHeight(image, &mut frame_height);
                            AImage_getPlaneData(image, 0, &mut data, &mut length);
                            AImage_getPlaneRowStride(image, 0, &mut row_stride);
                        }
                        if !data.is_null() && frame_width > 0 && frame_height > 0 {
                            let row_bytes = frame_width as usize * 4;
                            let stride = row_stride.max(frame_width * 4) as usize;
                            let mut rgba = vec![0u8; row_bytes * frame_height as usize];
                            for row in 0..frame_height as usize {
                                // SAFETY: the plane is valid until AImage_delete.
                                let src = unsafe {
                                    std::slice::from_raw_parts(data.add(row * stride), row_bytes)
                                };
                                rgba[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(src);
                            }
                            if let Ok(mut guard) = thread_shared.data.lock() {
                                *guard = rgba;
                            }
                            thread_shared
                                .width
                                .store(frame_width, std::sync::atomic::Ordering::Release);
                            thread_shared
                                .height
                                .store(frame_height, std::sync::atomic::Ordering::Release);
                        }
                        // SAFETY: the image was acquired above and is released once.
                        unsafe { AImage_delete(image) };
                    }
                });
            let Ok(thread) = thread else {
                AImageReader_delete(reader);
                return Err("frame worker failed".to_owned());
            };
            let surface_raw = ANativeWindow_toSurface(env.get_native_interface(), window);
            if surface_raw.is_null() {
                running.store(false, std::sync::atomic::Ordering::Release);
                let _ = thread.join();
                AImageReader_delete(reader);
                return Err("could not wrap the reader window".to_owned());
            }
            let surface = JObject::from_raw(surface_raw);
            let display = crate::display::create(
                env,
                "box-fast-frame",
                phys_width,
                phys_height,
                i32::from(width),
                i32::from(height),
                &surface,
            )?;
            let display = env
                .new_global_ref(display)
                .map_err(|error| error.to_string())?;
            let mut guard = FRAME_READER.lock().map_err(|error| error.to_string())?;
            *guard = Some(FrameReader {
                reader,
                running,
                shared,
                thread,
                display,
                phys_width,
                phys_height,
            });
        }
        Ok(())
    }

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
            buffer: *mut std::ffi::c_void,
            frames: i32,
            timeout_nanos: i64,
        ) -> i32;
        fn AAudioStream_requestStop(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_close(stream: *mut AAudioStream) -> i32;
    }

    #[repr(C)]
    struct AAudioStreamBuilder {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AAudioStream {
        _private: [u8; 0],
    }
    const AAUDIO_OK: i32 = 0;
    const AAUDIO_DIRECTION_INPUT: i32 = 1;
    const AAUDIO_FORMAT_PCM_I16: i32 = 1;
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    static AUDIO_CAPTURE_RUNNING: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    #[link(name = "android")]
    unsafe extern "C" {
        fn ANativeWindow_toSurface(
            env: *mut jni::sys::JNIEnv,
            window: *mut ANativeWindow,
        ) -> jni::sys::jobject;
    }

    #[link(name = "mediandk")]
    unsafe extern "C" {
        fn AMediaCodec_createEncoderByType(mime: *const std::ffi::c_char) -> *mut AMediaCodec;
        fn AMediaCodec_configure(
            codec: *mut AMediaCodec,
            format: *const AMediaFormat,
            surface: *mut std::ffi::c_void,
            crypto: *mut std::ffi::c_void,
            flags: u32,
        ) -> i32;
        fn AMediaCodec_createInputSurface(
            codec: *mut AMediaCodec,
            surface: *mut *mut ANativeWindow,
        ) -> i32;
        fn AMediaCodec_start(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_stop(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_delete(codec: *mut AMediaCodec) -> i32;
        fn AMediaCodec_dequeueOutputBuffer(
            codec: *mut AMediaCodec,
            info: *mut NdkBufferInfo,
            timeout_us: i64,
        ) -> isize;
        fn AMediaCodec_releaseOutputBuffer(
            codec: *mut AMediaCodec,
            index: usize,
            render: bool,
        ) -> i32;
        fn AMediaCodec_getOutputBuffer(
            codec: *mut AMediaCodec,
            index: usize,
            out_size: *mut usize,
        ) -> *mut u8;
        fn AMediaFormat_new() -> *mut AMediaFormat;
        fn AMediaFormat_setString(
            format: *mut AMediaFormat,
            key: *const std::ffi::c_char,
            value: *const std::ffi::c_char,
        );
        fn AMediaFormat_setInt32(
            format: *mut AMediaFormat,
            key: *const std::ffi::c_char,
            value: i32,
        );
        fn AMediaFormat_setInt64(
            format: *mut AMediaFormat,
            key: *const std::ffi::c_char,
            value: i64,
        );
        fn AMediaFormat_delete(format: *mut AMediaFormat);
    }
    /// Accessibility-event journal owned by Rust; Java only forwards events.
    static UI_EVENTS: Mutex<Option<UiEventBuffer>> = Mutex::new(None);
    /// Bumped whenever the accessibility tree may have changed.
    static UI_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    struct JniHandler<'local> {
        env: JNIEnv<'local>,
        class: JClass<'local>,
        m_ui_events: Option<JStaticMethodID>,
        m_ui_reset: Option<JStaticMethodID>,
        m_ui_window_count: Option<JStaticMethodID>,
        m_ui_window_props: Option<JStaticMethodID>,
        m_ui_window_root: Option<JStaticMethodID>,
        m_ui_children: Option<JStaticMethodID>,
        m_ui_node_props: Option<JStaticMethodID>,
        m_ui_perform: Option<JStaticMethodID>,
        input: Option<crate::jni_input::InputHandles<'local>>,
        uhid: Option<crate::uhid::UhidDeviceSet<std::fs::File>>,
        /// Last walked snapshot keyed by the Java generation counter.
        ui_cache: Option<(u64, box_proto::BoxLensSnapshot)>,
        delta_cache: UiDeltaCache,
        /// Last lazy attempt to (re)connect UiAutomation.
        ui_automation_attempt: Option<std::time::Instant>,
    }

    impl<'local> JniHandler<'local> {
        fn new(mut env: JNIEnv<'local>, class: JClass<'local>) -> Result<Self, String> {
            // Optional lookups must clear their pending exception: a failed
            // GetStaticMethodID otherwise poisons every later JNI call.
            fn optional(
                env: &mut JNIEnv<'_>,
                class: &JClass<'_>,
                name: &str,
                sig: &str,
            ) -> Option<JStaticMethodID> {
                match env.get_static_method_id(class, name, sig) {
                    Ok(id) => Some(id),
                    Err(_) => {
                        let _ = env.exception_clear();
                        None
                    }
                }
            }
            // Optional: older dex agents have no event journal.
            let m_ui_events = optional(&mut env, &class, "getUiEvents", "(J)[B");
            // Optional: minimal facade that lets Rust own the walk (Phase 1).
            let m_ui_reset = optional(&mut env, &class, "uiReset", "()V");
            let m_ui_window_count = optional(&mut env, &class, "uiWindowCount", "()I");
            let m_ui_window_props = optional(&mut env, &class, "uiWindowProps", "(I)[B");
            let m_ui_window_root = optional(&mut env, &class, "uiWindowRoot", "(I)J");
            let m_ui_children = optional(&mut env, &class, "uiChildren", "(J)[J");
            let m_ui_node_props = optional(&mut env, &class, "uiNodeProps", "(J)[B");
            let m_ui_perform = optional(&mut env, &class, "uiPerform", "(JILjava/lang/String;)Z");
            let input = crate::jni_input::InputHandles::new(&mut env);
            Ok(Self { env, class, m_ui_events, m_ui_reset, m_ui_window_count, m_ui_window_props, m_ui_window_root, m_ui_children, m_ui_node_props, m_ui_perform, input, uhid: None, ui_cache: None, delta_cache: UiDeltaCache::new(8), ui_automation_attempt: None })
        }

        /// True when Java's `sUiAutomation` holds a live object.
        fn ui_automation_connected(&mut self) -> bool {
            let value = self.env.get_static_field(
                &self.class,
                "sUiAutomation",
                "Landroid/app/UiAutomation;",
            );
            match value {
                Ok(value) => match value.l() {
                    Ok(object) => !object.is_null(),
                    Err(_) => {
                        clear_pending_exception(&mut self.env);
                        false
                    }
                },
                Err(_) => {
                    clear_pending_exception(&mut self.env);
                    false
                }
            }
        }

        /// Fail clearly instead of walking an empty tree when UiAutomation is
        /// missing (for example while another agent holds the single slot).
        /// Retries the connection at most every two seconds so the agent
        /// recovers on its own once the slot becomes free.
        fn ensure_ui_automation(&mut self) -> Result<(), String> {
            if self.ui_automation_connected() {
                return Ok(());
            }
            let now = std::time::Instant::now();
            let due = self.ui_automation_attempt.is_none_or(|last| {
                now.duration_since(last) >= std::time::Duration::from_secs(2)
            });
            if due {
                self.ui_automation_attempt = Some(now);
                if init_ui_automation(&mut self.env, &self.class).is_ok()
                    && self.ui_automation_connected()
                {
                    return Ok(());
                }
                clear_pending_exception(&mut self.env);
            }
            Err(
                "UI automation is not connected (another process may hold the UiAutomation slot)"
                    .to_owned(),
            )
        }

        /// The Rust walker is the default once the dex exposes the facade;
        /// `BOX_UI_WALKER=java` keeps the legacy path for A/B comparison.
        fn ui_generation(&mut self) -> Result<u64, String> {
            Ok(UI_GENERATION.load(std::sync::atomic::Ordering::Acquire))
        }

        /// Walk with the Rust-owned cache unless `refresh` is set.
        fn current_ui_snapshot_with(
            &mut self,
            refresh: bool,
        ) -> Result<box_proto::BoxLensSnapshot, String> {
            if !self.rust_walker_enabled() {
                return Err("the Java facade does not expose the UI tree".to_owned());
            }
            self.ensure_ui_automation()?;
            let generation = self.ui_generation().ok();
            if !refresh
                && let (Some(generation), Some((cached, snapshot))) = (generation, &self.ui_cache)
                && *cached == generation
            {
                return Ok(snapshot.clone());
            }
            let snapshot = ui_walk::walk_ui_tree(self)?;
            if let Some(generation) = generation {
                self.ui_cache = Some((generation, snapshot.clone()));
            }
            Ok(snapshot)
        }

        fn current_ui_snapshot(&mut self) -> Result<box_proto::BoxLensSnapshot, String> {
            self.current_ui_snapshot_with(false)
        }

        fn rust_walker_enabled(&self) -> bool {
            self.m_ui_reset.is_some()
                && self.m_ui_window_count.is_some()
                && self.m_ui_window_props.is_some()
                && self.m_ui_window_root.is_some()
                && self.m_ui_children.is_some()
                && self.m_ui_node_props.is_some()
        }

        fn in_frame<T>(&mut self, f: impl FnOnce(&mut JNIEnv<'_>, &JClass<'local>) -> Result<T, String>) -> Result<T, String> {
            let class = &self.class;
            let res = self.env.with_local_frame(16, |env| -> Result<Result<T, String>, jni::errors::Error> {
                Ok(f(env, class))
            });
            match res {
                Ok(inner) => {
                    if inner.is_err() && self.env.exception_check().unwrap_or(false) {
                        let _ = self.env.exception_clear();
                    }
                    inner
                }
                Err(e) => {
                    if self.env.exception_check().unwrap_or(false) {
                        let _ = self.env.exception_clear();
                    }
                    Err(e.to_string())
                }
            }
        }
    }

    /// `call_method` that yields an object, clearing a pending exception when
    /// the call fails so the next JNI call cannot abort ART.
    fn call_object_method<'local>(
        env: &mut JNIEnv<'local>,
        object: &JObject<'_>,
        method: &str,
        sig: &str,
        args: &[JValue<'_, '_>],
    ) -> Option<JObject<'local>> {
        match env.call_method(object, method, sig, args) {
            Ok(value) => match value.l() {
                Ok(result) => Some(result),
                Err(_) => {
                    clear_pending_exception(env);
                    None
                }
            },
            Err(_) => {
                clear_pending_exception(env);
                None
            }
        }
    }

    /// `call_method` that yields an int, clearing a pending exception on failure.
    fn call_int_method(
        env: &mut JNIEnv<'_>,
        object: &JObject<'_>,
        method: &str,
        sig: &str,
        args: &[JValue<'_, '_>],
    ) -> Option<i32> {
        match env.call_method(object, method, sig, args) {
            Ok(value) => match value.i() {
                Ok(result) => Some(result),
                Err(_) => {
                    clear_pending_exception(env);
                    None
                }
            },
            Err(_) => {
                clear_pending_exception(env);
                None
            }
        }
    }

    fn call_string_method(env: &mut JNIEnv<'_>, object: &JObject<'_>, method: &str) -> String {
        let Some(value) =
            call_object_method(env, object, method, "()Ljava/lang/CharSequence;", &[])
        else {
            return String::new();
        };
        if value.is_null() {
            return String::new();
        }
        let Some(text) = call_object_method(env, &value, "toString", "()Ljava/lang/String;", &[])
        else {
            return String::new();
        };
        if text.is_null() {
            return String::new();
        }
        match env.get_string(&JString::from(text)) {
            Ok(value) => value.into(),
            Err(_) => {
                clear_pending_exception(env);
                String::new()
            }
        }
    }

    /// Java listener callback: extract the event in Rust, bump the generation
    /// and append it to the Rust journal.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeUiEvent<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        event: JObject<'local>,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let event_type =
                call_int_method(&mut env, &event, "getEventType", "()I", &[]).unwrap_or(0);
            let window_id =
                call_int_method(&mut env, &event, "getWindowId", "()I", &[]).unwrap_or(0);
            let package = call_string_method(&mut env, &event, "getPackageName");
            let class = call_string_method(&mut env, &event, "getClassName");
            let mut text = String::new();
            if let Some(list) =
                call_object_method(&mut env, &event, "getText", "()Ljava/util/List;", &[])
                && !list.is_null()
            {
                let count = call_int_method(&mut env, &list, "size", "()I", &[]).unwrap_or(0);
                for index in 0..count {
                    if let Some(item) = call_object_method(
                        &mut env,
                        &list,
                        "get",
                        "(I)Ljava/lang/Object;",
                        &[JValue::Int(index)],
                    ) && !item.is_null()
                    {
                        if let Some(part) = call_object_method(
                            &mut env,
                            &item,
                            "toString",
                            "()Ljava/lang/String;",
                            &[],
                        ) && !part.is_null()
                        {
                            match env.get_string(&JString::from(part)) {
                                Ok(part) => text.push_str(&String::from(part)),
                                Err(_) => clear_pending_exception(&mut env),
                            }
                        }
                    }
                }
            }
            if matches!(event_type, 0x20 | 0x800 | 0x1000 | 0x400000 | 0x10) {
                UI_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            }
            if let Ok(mut guard) = UI_EVENTS.lock() {
                guard
                    .get_or_insert_with(|| UiEventBuffer::new(128))
                    .push(event_type as u32, window_id, &package, &class, &text);
            }
            clear_pending_exception(&mut env);
        }));
    }

    fn read_packed_i32(buf: &[u8], pos: &mut usize) -> Result<i32, String> {
        let end = *pos + 4;
        let slice = buf.get(*pos..end).ok_or("truncated packed int")?;
        *pos = end;
        Ok(i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn read_packed_u8(buf: &[u8], pos: &mut usize) -> Result<u8, String> {
        let value = *buf.get(*pos).ok_or("truncated packed byte")?;
        *pos += 1;
        Ok(value)
    }

    fn read_packed_str(buf: &[u8], pos: &mut usize) -> Result<String, String> {
        let hi = *buf.get(*pos).ok_or("truncated string length")? as usize;
        let lo = *buf.get(*pos + 1).ok_or("truncated string length")? as usize;
        *pos += 2;
        let end = *pos + ((hi << 8) | lo);
        let slice = buf.get(*pos..end).ok_or("truncated string")?;
        *pos = end;
        String::from_utf8(slice.to_vec()).map_err(|e| e.to_string())
    }

    /// Latest RGBA frame captured by the Rust AImageReader, if any.
    fn latest_frame() -> Option<(Vec<u8>, u32, u32)> {
        use std::sync::atomic::Ordering;
        let shared = FRAME_READER
            .lock()
            .ok()?
            .as_ref()
            .map(|frame| std::sync::Arc::clone(&frame.shared))?;
        let width = shared.width.load(Ordering::Acquire);
        let height = shared.height.load(Ordering::Acquire);
        if width <= 0 || height <= 0 {
            return None;
        }
        let data = shared.data.lock().ok()?.clone();
        if data.len() < width as usize * height as usize * 4 {
            return None;
        }
        Some((data, width as u32, height as u32))
    }

    impl<'local> JniHandler<'local> {
        /// One-shot `UiAutomation.takeScreenshot` when the warm reader is not ready.
        fn fallback_screenshot(&mut self) -> Result<(Vec<u8>, u32, u32), String> {
            let result = (|| -> Result<(Vec<u8>, u32, u32), String> {
                let automation = self
                    .env
                    .get_static_field(
                        &self.class,
                        "sUiAutomation",
                        "Landroid/app/UiAutomation;",
                    )
                    .map_err(|error| format!("sUiAutomation: {error}"))?
                    .l()
                    .map_err(|error| format!("sUiAutomation value: {error}"))?;
                if automation.is_null() {
                    return Err("UI automation unavailable".to_owned());
                }
                let bitmap = self
                    .env
                    .call_method(
                        &automation,
                        "takeScreenshot",
                        "()Landroid/graphics/Bitmap;",
                        &[],
                    )
                    .map_err(|error| format!("takeScreenshot: {error}"))?
                    .l()
                    .map_err(|error| format!("takeScreenshot value: {error}"))?;
                if bitmap.is_null() {
                    return Err("takeScreenshot returned null".to_owned());
                }
                // takeScreenshot returns a Config#HARDWARE bitmap on Android 14;
                // copyPixelsToBuffer rejects those, so copy into ARGB_8888 first.
                let config_class = self
                    .env
                    .find_class("android/graphics/Bitmap$Config")
                    .map_err(|error| format!("Bitmap.Config: {error}"))?;
                let argb_8888 = self
                    .env
                    .get_static_field(
                        &config_class,
                        "ARGB_8888",
                        "Landroid/graphics/Bitmap$Config;",
                    )
                    .map_err(|error| format!("Bitmap.Config.ARGB_8888: {error}"))?
                    .l()
                    .map_err(|error| format!("Bitmap.Config.ARGB_8888 value: {error}"))?;
                let software = self
                    .env
                    .call_method(
                        &bitmap,
                        "copy",
                        "(Landroid/graphics/Bitmap$Config;Z)Landroid/graphics/Bitmap;",
                        &[JValue::Object(&argb_8888), JValue::Bool(0)],
                    )
                    .map_err(|error| format!("Bitmap.copy: {error}"))?
                    .l()
                    .map_err(|error| format!("Bitmap.copy value: {error}"))?;
                let _ = self.env.call_method(&bitmap, "recycle", "()V", &[]);
                if software.is_null() {
                    return Err("Bitmap.copy returned null".to_owned());
                }
                let width = self
                    .env
                    .call_method(&software, "getWidth", "()I", &[])
                    .and_then(|value| value.i())
                    .map_err(|error| format!("Bitmap.getWidth: {error}"))? as u32;
                let height = self
                    .env
                    .call_method(&software, "getHeight", "()I", &[])
                    .and_then(|value| value.i())
                    .map_err(|error| format!("Bitmap.getHeight: {error}"))? as u32;
                if width == 0 || height == 0 {
                    return Err("takeScreenshot returned an empty bitmap".to_owned());
                }
                let mut pixels = vec![0u8; width as usize * height as usize * 4];
                let direct = unsafe {
                    self.env
                        .new_direct_byte_buffer(pixels.as_mut_ptr(), pixels.len())
                }
                .map_err(|error| format!("direct buffer: {error}"))?;
                let copied = self.env.call_method(
                    &software,
                    "copyPixelsToBuffer",
                    "(Ljava/nio/Buffer;)V",
                    &[JValue::Object(&direct)],
                );
                match copied {
                    Ok(_) => {
                        let _ = self.env.call_method(&software, "recycle", "()V", &[]);
                        Ok((pixels, width, height))
                    }
                    Err(error) => Err(format!("copyPixelsToBuffer: {error}")),
                }
            })();
            if result.is_err() {
                clear_pending_exception(&mut self.env);
            }
            result
        }
    }

    impl<'local> UiFacade for JniHandler<'local> {
        fn reset(&mut self) -> Result<(), String> {
            let m = self.m_ui_reset.ok_or("uiReset is not supported")?;
            self.in_frame(|env, class| {
                unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Primitive(Primitive::Void),
                        &[],
                    )
                }
                .map_err(|e| e.to_string())?;
                Ok(())
            })
        }

        fn window_count(&mut self) -> Result<usize, String> {
            let m = self.m_ui_window_count.ok_or("uiWindowCount is not supported")?;
            self.in_frame(|env, class| {
                let res = unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Primitive(Primitive::Int),
                        &[],
                    )
                }
                .map_err(|e| e.to_string())?;
                Ok(res.i().map_err(|e| e.to_string())?.max(0) as usize)
            })
        }

        fn window_props(&mut self, index: usize) -> Result<box_proto::BoxLensWindow, String> {
            let m = self.m_ui_window_props.ok_or("uiWindowProps is not supported")?;
            self.in_frame(|env, class| {
                let res = unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Object,
                        &[JValue::Int(index as i32).as_jni()],
                    )
                }
                .map_err(|e| e.to_string())?;
                let obj = res.l().map_err(|e| e.to_string())?;
                if obj.is_null() {
                    return Err("uiWindowProps returned null".to_owned());
                }
                let bytes = env
                    .convert_byte_array(JByteArray::from(obj))
                    .map_err(|e| e.to_string())?;
                let mut pos = 0usize;
                let id = read_packed_i32(&bytes, &mut pos)?;
                let layer = read_packed_i32(&bytes, &mut pos)?;
                let mut bounds = [0i32; 4];
                for slot in &mut bounds {
                    *slot = read_packed_i32(&bytes, &mut pos)?;
                }
                let kind = read_packed_u8(&bytes, &mut pos)?.min(box_proto::UI_WINDOW_OTHER);
                let state = read_packed_u8(&bytes, &mut pos)?;
                let title = read_packed_str(&bytes, &mut pos)?;
                Ok(box_proto::BoxLensWindow {
                    id,
                    kind,
                    layer,
                    active: state & 1 != 0,
                    focused: state & 2 != 0,
                    bounds,
                    title,
                })
            })
        }

        fn window_root(&mut self, index: usize) -> Result<u64, String> {
            let m = self.m_ui_window_root.ok_or("uiWindowRoot is not supported")?;
            self.in_frame(|env, class| {
                let res = unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Primitive(Primitive::Long),
                        &[JValue::Int(index as i32).as_jni()],
                    )
                }
                .map_err(|e| e.to_string())?;
                Ok(res.j().map_err(|e| e.to_string())?.max(0) as u64)
            })
        }

        fn children(&mut self, handle: u64) -> Result<Vec<u64>, String> {
            let m = self.m_ui_children.ok_or("uiChildren is not supported")?;
            self.in_frame(|env, class| {
                let res = unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Object,
                        &[JValue::Long(handle as i64).as_jni()],
                    )
                }
                .map_err(|e| e.to_string())?;
                let obj = res.l().map_err(|e| e.to_string())?;
                if obj.is_null() {
                    return Ok(Vec::new());
                }
                let array = JLongArray::from(obj);
                let len = env
                    .get_array_length(&array)
                    .map_err(|e| e.to_string())? as usize;
                let mut raw = vec![0i64; len];
                env.get_long_array_region(&array, 0, &mut raw)
                    .map_err(|e| e.to_string())?;
                Ok(raw.into_iter().map(|value| value.max(0) as u64).collect())
            })
        }

        fn node_props(&mut self, handle: u64) -> Result<RawNodeProps, String> {
            let m = self.m_ui_node_props.ok_or("uiNodeProps is not supported")?;
            self.in_frame(|env, class| {
                let res = unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Object,
                        &[JValue::Long(handle as i64).as_jni()],
                    )
                }
                .map_err(|e| e.to_string())?;
                let obj = res.l().map_err(|e| e.to_string())?;
                if obj.is_null() {
                    return Err("uiNodeProps returned null".to_owned());
                }
                let bytes = env
                    .convert_byte_array(JByteArray::from(obj))
                    .map_err(|e| e.to_string())?;
                let mut pos = 0usize;
                let window_id = read_packed_i32(&bytes, &mut pos)?;
                let mut bounds = [0i32; 4];
                for slot in &mut bounds {
                    *slot = read_packed_i32(&bytes, &mut pos)?;
                }
                let actions = read_packed_i32(&bytes, &mut pos)? as u32;
                let flags = read_packed_i32(&bytes, &mut pos)? as u32;
                Ok(RawNodeProps {
                    window_id,
                    bounds,
                    actions,
                    flags,
                    id: read_packed_str(&bytes, &mut pos)?,
                    text: read_packed_str(&bytes, &mut pos)?,
                    desc: read_packed_str(&bytes, &mut pos)?,
                    hint: read_packed_str(&bytes, &mut pos)?,
                    state_desc: read_packed_str(&bytes, &mut pos)?,
                    class: read_packed_str(&bytes, &mut pos)?,
                    package: read_packed_str(&bytes, &mut pos)?,
                })
            })
        }

        fn perform(&mut self, handle: u64, action: u32, text: &str) -> Result<bool, String> {
            let m = self.m_ui_perform.ok_or("uiPerform is not supported")?;
            self.in_frame(|env, class| {
                let jtext = env.new_string(text).map_err(|e| e.to_string())?;
                let res = unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Primitive(Primitive::Boolean),
                        &[
                            JValue::Long(handle as i64).as_jni(),
                            JValue::Int(action as i32).as_jni(),
                            JValue::Object(&jtext).as_jni(),
                        ],
                    )
                }
                .map_err(|e| e.to_string())?;
                Ok(res.z().unwrap_or(false))
            })
        }
    }

    impl<'local> ControlHandler for JniHandler<'local> {
        fn set_display_power(&mut self, mode: DisplayPowerMode) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .set_display_power(env, mode as i32);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn set_clipboard(&mut self, text: &str, paste: bool) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .set_clipboard(env, text, paste);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn inject_touch(&mut self, action: TouchAction, pointer_id: u64, x: i32, y: i32) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .inject_touch(env, action, pointer_id, x, y);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn inject_key(&mut self, keycode: i32) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .inject_key(env, keycode);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn inject_key_meta(&mut self, keycode: i32, metastate: i32) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .inject_key_meta(env, keycode, metastate);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn inject_scroll(&mut self, x: i32, y: i32, hscroll: i32, vscroll: i32) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .inject_scroll(env, x, y, hscroll, vscroll);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn get_ui_tree(&mut self) -> Result<String, String> {
            let snapshot = self.current_ui_snapshot()?;
            Ok(ui_walk::legacy_json(&snapshot))
        }

        fn get_ui_tree_bin(&mut self) -> Result<Vec<u8>, String> {
            let snapshot = self.current_ui_snapshot()?;
            box_proto::encode_box_lens_tree(
                snapshot.active_package.as_deref(),
                &snapshot.windows,
                &snapshot.nodes,
            )
            .map_err(|error| error.to_string())
        }

        fn get_ui_events(&mut self, since: u64) -> Result<Vec<u8>, String> {
            // Rust owns the journal; Java forwards events through nativeUiEvent.
            let events = {
                let guard = UI_EVENTS.lock().map_err(|error| error.to_string())?;
                guard
                    .as_ref()
                    .filter(|buffer| buffer.seq() > 0)
                    .map(|buffer| buffer.since(since))
            };
            if let Some(events) = events {
                return box_proto::encode_box_lens_events(&events).map_err(|error| error.to_string());
            }
            // Fallback for a dex that still keeps the journal in Java.
            let Some(m) = self.m_ui_events else {
                return Err("UI events are not supported by this agent".to_owned());
            };
            self.in_frame(|env, class| {
                let res = unsafe {
                    env.call_static_method_unchecked(
                        class,
                        m,
                        ReturnType::Object,
                        &[JValue::Long(since as i64).as_jni()],
                    )
                }
                .map_err(|e| e.to_string())?;
                let obj = res.l().map_err(|e| e.to_string())?;
                env.convert_byte_array(JByteArray::from(obj))
                    .map_err(|e| e.to_string())
            })
        }

        fn get_ui_delta(&mut self, base_seq: u64) -> Result<ControlMsg, String> {
            // The current tree comes from the existing Java method; the splice
            // is computed in Rust so old dex agents keep working unchanged.
            let bytes = self.get_ui_snapshot(false)?;
            let current =
                box_proto::decode_box_lens_snapshot(&bytes).map_err(|error| error.to_string())?;
            match self.delta_cache.delta_since(base_seq, current.clone()) {
                Some(delta) => {
                    let encoded =
                        box_proto::encode_box_lens_delta(&delta).map_err(|error| error.to_string())?;
                    Ok(ControlMsg::UiDelta(encoded))
                }
                None => {
                    // Label the full snapshot so the next request can use it as
                    // a delta base (the host assigns base_seq + 1).
                    self.delta_cache.store_at(base_seq + 1, current);
                    Ok(ControlMsg::UiSnapshot(bytes))
                }
            }
        }

        fn get_ui_snapshot(&mut self, refresh: bool) -> Result<Vec<u8>, String> {
            let snapshot = self.current_ui_snapshot_with(refresh)?;
            box_proto::encode_box_lens_snapshot(&snapshot).map_err(|error| error.to_string())
        }

        fn get_clipboard(&mut self) -> Result<String, String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .get_clipboard(env);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn exec_shell(&mut self, cmd: &str) -> Result<String, String> {
            let trimmed = cmd.trim();
            // Fast path for getprop, like the old Java worker.
            if let Some(key) = trimmed.strip_prefix("getprop ") {
                let key = key.trim();
                if !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                {
                    let class = self
                        .env
                        .find_class("android/os/SystemProperties")
                        .map_err(|error| error.to_string())?;
                    let get = self
                        .env
                        .get_static_method_id(
                            &class,
                            "get",
                            "(Ljava/lang/String;)Ljava/lang/String;",
                        )
                        .map_err(|error| error.to_string())?;
                    let key = self
                        .env
                        .new_string(key)
                        .map_err(|error| error.to_string())?;
                    let value = unsafe {
                        self.env.call_static_method_unchecked(
                            &class,
                            get,
                            ReturnType::Object,
                            &[JValue::Object(&key).as_jni()],
                        )
                    }
                    .map_err(|error| error.to_string())?
                    .l()
                    .map_err(|error| error.to_string())?;
                    if !value.is_null() {
                        let value = JString::from(value);
                        let value: String = self
                            .env
                            .get_string(&value)
                            .map_err(|error| error.to_string())?
                            .into();
                        return Ok(format!("{value}\n"));
                    }
                }
            }
            shell::run(trimmed).map_err(|error| error.to_string())
        }

        fn inject_mouse(&mut self, action: MouseAction, buttons: u32, x: i32, y: i32) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .inject_mouse(env, action, buttons, x, y);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }
        fn find_ui_node(&mut self, query: &str) -> Result<String, String> {
            if !self.rust_walker_enabled() {
                return Err("the Java facade does not expose the UI tree".to_owned());
            }
            self.ensure_ui_automation()?;
            let selector = Selector::parse(query);
            match ui_walk::find_ui_node(self, &selector).map_err(|error| error)? {
                Some(found) => Ok(ui_walk::found_node_json(&found)),
                None => Ok("[]".to_owned()),
            }
        }

        fn perform_ui_node(
            &mut self,
            query: &str,
            action: u32,
            text: &str,
        ) -> Result<(bool, String), String> {
            if self.rust_walker_enabled() {
                self.ensure_ui_automation()?;
                let selector = Selector::parse(query);
                match ui_walk::find_ui_node(self, &selector) {
                    Ok(Some(found)) => {
                        let performed = self.perform(found.handle, action, text)?;
                        return Ok((performed, ui_walk::found_node_json(&found)));
                    }
                    Ok(None) => return Ok((false, "[]".to_owned())),
                    Err(_) => {}
                }
            }
            Err("UI actions require the Rust walker".to_owned())
        }

        fn list_displays(&mut self) -> Result<Vec<box_proto::DisplayDescriptor>, String> {
            let result = crate::display::list(&mut self.env);
            if result.is_err() {
                clear_pending_exception(&mut self.env);
            }
            result
        }

        fn create_uhid(&mut self, kind: box_proto::HidDeviceKind) -> Result<(), String> {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/uhid")
                .map_err(|error| format!("open /dev/uhid for {}: {error}", kind.as_str()))?;
            self.uhid
                .get_or_insert_with(crate::uhid::UhidDeviceSet::new)
                .create(kind, file)
        }

        fn destroy_uhid(&mut self, kind: box_proto::HidDeviceKind) -> Result<(), String> {
            match self.uhid.as_mut() {
                Some(uhid) => uhid.destroy(kind),
                None => Ok(()),
            }
        }

        fn uhid_input(
            &mut self,
            kind: box_proto::HidDeviceKind,
            report: &[u8],
        ) -> Result<(), String> {
            self.uhid
                .as_mut()
                .ok_or_else(|| "UHID input received before UhidCreate".to_owned())?
                .input(kind, report)
        }

        fn set_audio_config(
            &mut self,
            direction: box_proto::AudioDirection,
            codec: box_proto::AudioCodec,
            sample_rate: u32,
            channels: u8,
        ) -> Result<(), String> {
            if codec != box_proto::AudioCodec::Pcm16 {
                return Err(format!("unsupported audio codec {codec:?} (only pcm16)"));
            }
            if sample_rate != 48_000 || channels != 2 {
                return Err(format!(
                    "unsupported audio format {sample_rate} Hz / {channels} ch (expected 48000 Hz / 2 ch)"
                ));
            }
            if direction == box_proto::AudioDirection::Downlink {
                return Err(
                    "audio output (playback) capture is not supported by this agent; use --audio-source=mic"
                        .to_owned(),
                );
            }
            AUDIO_DIRECTION.store(direction as u8, std::sync::atomic::Ordering::Release);
            Ok(())
        }

        fn resolve_app(&mut self, name: &str) -> Result<String, String> {
            let class = self
                .env
                .find_class("com/bizbox/boxagent/Server")
                .map_err(|error| format!("Server class: {error}"))?;
            let method = self
                .env
                .get_static_method_id(
                    &class,
                    "resolveAppName",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                )
                .map_err(|error| format!("Server.resolveAppName lookup: {error}"))?;
            let jname = self
                .env
                .new_string(name)
                .map_err(|error| format!("resolveAppName argument: {error}"))?;
            let value = unsafe {
                self.env.call_static_method_unchecked(
                    &class,
                    method,
                    ReturnType::Object,
                    &[JValue::Object(&jname).as_jni()],
                )
            }
            .map_err(|error| format!("Server.resolveAppName: {error}"))?
            .l()
            .map_err(|error| format!("Server.resolveAppName value: {error}"))?;
            if value.is_null() {
                return Err(format!("no installed app matches '{name}'"));
            }
            let value = JString::from(value);
            self.env
                .get_string(&value)
                .map(|text| text.into())
                .map_err(|error| format!("Server.resolveAppName text: {error}"))
        }

        fn keep_active(&mut self) -> Result<(), String> {
            let class = self
                .env
                .find_class("com/bizbox/boxagent/Server")
                .map_err(|error| format!("Server class: {error}"))?;
            let method = self
                .env
                .get_static_method_id(&class, "keepActive", "(I)Z")
                .map_err(|error| format!("Server.keepActive lookup: {error}"))?;
            let active = unsafe {
                self.env.call_static_method_unchecked(
                    &class,
                    method,
                    ReturnType::Primitive(Primitive::Boolean),
                    &[JValue::Int(crate::jni_input::target_display_id()).as_jni()],
                )
            }
            .map_err(|error| format!("Server.keepActive: {error}"))?
            .z()
            .map_err(|error| format!("Server.keepActive value: {error}"))?;
            if active {
                Ok(())
            } else {
                Err("could not signal user activity on this device".to_owned())
            }
        }

        fn inject_text(&mut self, text: &str) -> Result<(), String> {
            let Self { env, input, .. } = self;
            let result = input
                .as_mut()
                .ok_or_else(|| "input bridge unavailable".to_owned())?
                .inject_text(env, text);
            if result.is_err() {
                clear_pending_exception(env);
            }
            result
        }

        fn get_frame(&mut self, max_size: u16, format: FrameFormat, quality: u8) -> Result<(u16, u16, Vec<u8>), String> {
            // Rust owns the warm reader, the scaling and the JPEG/PNG encode.
            ensure_warm_frame_reader(&mut self.env)
                .inspect_err(|error| eprintln!("box-agent: warm frame reader: {error}"))?;
            // Same policy as the old Java path: the 720p warm reader only
            // serves requests it can satisfy by scaling down.
            let warm = if max_size > 0 && max_size <= 720 {
                latest_frame().filter(|(_, width, height)| {
                    u32::from(max_size) <= (*width).max(*height)
                })
            } else {
                None
            };
            let (pixels, width, height) = match warm {
                Some(frame) => frame,
                None => self
                    .fallback_screenshot()
                    .inspect_err(|error| eprintln!("box-agent: fallback screenshot: {error}"))?,
            };
            crate::frame_encode::encode_frame(&pixels, width, height, max_size, format as i32, quality)
                .ok_or_else(|| "could not encode the frame".to_owned())
        }
    }

    fn bind_abstract(name: &str) -> io::Result<UnixListener> {
        let addr = SocketAddr::from_abstract_name(name.as_bytes())?;
        UnixListener::bind_addr(&addr)
    }

    fn verify_shell_peer(stream: &UnixStream) -> bool {
        use std::os::unix::io::AsRawFd;
        #[repr(C)]
        struct Ucred {
            pid: i32,
            uid: u32,
            gid: u32,
        }
        unsafe extern "C" {
            fn getsockopt(
                sockfd: i32,
                level: i32,
                optname: i32,
                optval: *mut core::ffi::c_void,
                optlen: *mut u32,
            ) -> i32;
        }
        const SOL_SOCKET: i32 = 1;
        const SO_PEERCRED: i32 = 17;
        let mut cred = Ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
        let mut len = core::mem::size_of::<Ucred>() as u32;
        let rc = unsafe {
            getsockopt(
                stream.as_raw_fd(),
                SOL_SOCKET,
                SO_PEERCRED,
                (&mut cred as *mut Ucred).cast(),
                &mut len,
            )
        };
        rc == 0 && (cred.uid == 0 || cred.uid == 2000)
    }

    /// Drop a pending Java exception. ART aborts when a JNI lookup tries to
    /// raise a second exception while one is already pending, so every failed
    /// optional lookup must clear before the next call.
    fn clear_pending_exception(env: &mut JNIEnv<'_>) {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    /// Construct and connect `UiAutomation`, tune its service info and install
    /// the minimal Java listener (`Server.sUiListener`).
    fn init_ui_automation(env: &mut JNIEnv<'_>, class: &JClass<'_>) -> Result<(), String> {
        let result = init_ui_automation_inner(env, class);
        if result.is_err() {
            clear_pending_exception(env);
        }
        result
    }

    fn init_ui_automation_inner(env: &mut JNIEnv<'_>, class: &JClass<'_>) -> Result<(), String> {
        let handler_thread_class = env
            .find_class("android/os/HandlerThread")
            .map_err(|error| format!("HandlerThread class: {error}"))?;
        let thread_name = env
            .new_string("box-uiautomation")
            .map_err(|error| format!("thread name: {error}"))?;
        let handler_thread = env
            .new_object(
                &handler_thread_class,
                "(Ljava/lang/String;)V",
                &[JValue::Object(&thread_name)],
            )
            .map_err(|error| format!("HandlerThread(): {error}"))?;
        env.call_method(&handler_thread, "start", "()V", &[])
            .map_err(|error| format!("HandlerThread.start: {error}"))?;
        let looper = env
            .call_method(&handler_thread, "getLooper", "()Landroid/os/Looper;", &[])
            .map_err(|error| format!("HandlerThread.getLooper: {error}"))?
            .l()
            .map_err(|error| format!("HandlerThread.getLooper value: {error}"))?;

        let connection_class = env
            .find_class("android/app/UiAutomationConnection")
            .map_err(|error| format!("UiAutomationConnection class: {error}"))?;
        let connection = env
            .new_object(&connection_class, "()V", &[])
            .map_err(|error| format!("UiAutomationConnection(): {error}"))?;
        let automation_class = env
            .find_class("android/app/UiAutomation")
            .map_err(|error| format!("UiAutomation class: {error}"))?;
        let automation = env
            .new_object(
                &automation_class,
                "(Landroid/os/Looper;Landroid/app/IUiAutomationConnection;)V",
                &[JValue::Object(&looper), JValue::Object(&connection)],
            )
            .map_err(|error| format!("UiAutomation(looper, connection): {error}"))?;

        // Android 14 takes a flags argument, older releases do not.
        let connected = match env.get_method_id(&automation_class, "connect", "(I)V") {
            Ok(connect) => unsafe {
                env.call_method_unchecked(
                    &automation,
                    connect,
                    ReturnType::Primitive(Primitive::Void),
                    &[JValue::Int(1).as_jni()],
                )
            },
            Err(_) => {
                clear_pending_exception(env);
                let connect = env
                    .get_method_id(&automation_class, "connect", "()V")
                    .map_err(|error| format!("UiAutomation.connect() lookup: {error}"))?;
                unsafe {
                    env.call_method_unchecked(
                        &automation,
                        connect,
                        ReturnType::Primitive(Primitive::Void),
                        &[],
                    )
                }
            }
        };
        connected.map_err(|error| format!("UiAutomation.connect: {error}"))?;

        // Best effort: ask for interactive windows and view ids.
        let tuned = (|| -> Result<(), String> {
            let info = env
                .call_method(
                    &automation,
                    "getServiceInfo",
                    "()Landroid/accessibilityservice/AccessibilityServiceInfo;",
                    &[],
                )
                .map_err(|error| format!("getServiceInfo: {error}"))?
                .l()
                .map_err(|error| format!("getServiceInfo value: {error}"))?;
            if info.is_null() {
                return Ok(());
            }
            let info_class = env
                .find_class("android/accessibilityservice/AccessibilityServiceInfo")
                .map_err(|error| format!("AccessibilityServiceInfo class: {error}"))?;
            let retrieve = env
                .get_static_field(&info_class, "FLAG_RETRIEVE_INTERACTIVE_WINDOWS", "I")
                .map_err(|error| format!("FLAG_RETRIEVE_INTERACTIVE_WINDOWS: {error}"))?
                .i()
                .map_err(|error| format!("FLAG_RETRIEVE_INTERACTIVE_WINDOWS value: {error}"))?;
            let view_ids = env
                .get_static_field(&info_class, "FLAG_REPORT_VIEW_IDS", "I")
                .map_err(|error| format!("FLAG_REPORT_VIEW_IDS: {error}"))?
                .i()
                .map_err(|error| format!("FLAG_REPORT_VIEW_IDS value: {error}"))?;
            let flags = env
                .get_field(&info, "flags", "I")
                .map_err(|error| format!("service info flags: {error}"))?
                .i()
                .map_err(|error| format!("service info flags value: {error}"))?;
            env.set_field(&info, "flags", "I", JValue::Int(flags | retrieve | view_ids))
                .map_err(|error| format!("set service info flags: {error}"))?;
            env.call_method(
                &automation,
                "setServiceInfo",
                "(Landroid/accessibilityservice/AccessibilityServiceInfo;)V",
                &[JValue::Object(&info)],
            )
            .map_err(|error| format!("setServiceInfo: {error}"))?;
            Ok(())
        })();
        if let Err(error) = tuned {
            // Best effort only: clear the exception and continue.
            clear_pending_exception(env);
            eprintln!("box-agent: ui automation service info: {error}");
        }

        let listener = env
            .get_static_field(
                class,
                "sUiListener",
                "Landroid/app/UiAutomation$OnAccessibilityEventListener;",
            )
            .map_err(|error| format!("sUiListener: {error}"))?
            .l()
            .map_err(|error| format!("sUiListener value: {error}"))?;
        env.call_method(
            &automation,
            "setOnAccessibilityEventListener",
            "(Landroid/app/UiAutomation$OnAccessibilityEventListener;)V",
            &[JValue::Object(&listener)],
        )
        .map_err(|error| format!("setOnAccessibilityEventListener: {error}"))?;
        let field = env
            .get_static_field_id(class, "sUiAutomation", "Landroid/app/UiAutomation;")
            .map_err(|error| format!("sUiAutomation field: {error}"))?;
        env.set_static_field(class, field, JValue::Object(&automation))
            .map_err(|error| format!("sUiAutomation assign: {error}"))?;
        Ok(())
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeStartServer<'local>(
        mut env: JNIEnv<'local>,
        class: JClass<'local>,
        ctrl_socket: JString<'local>,
    ) -> jint {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Ok(name_jstr) = env.get_string(&ctrl_socket) else {
                return -1;
            };
            let name: String = name_jstr.into();
            if !name.starts_with("box_adb_m_") {
                if let Err(error) = init_ui_automation(&mut env, &class) {
                    eprintln!("box-agent: ui automation init failed: {error}");
                }
                clear_pending_exception(&mut env);
            }
            let Ok(mut handler) = JniHandler::new(env, class) else {
                return -4;
            };

            if let Some(port_str) = name.strip_prefix("tcp:") {
                let Ok(listener) = TcpListener::bind(format!("127.0.0.1:{port_str}")) else {
                    return -2;
                };
                serve_incoming_multiplexed(
                    std::iter::from_fn(move || {
                        Some(listener.accept().map(|(s, _)| {
                            let _ = s.set_nodelay(true);
                            s
                        }))
                    }),
                    &mut handler,
                );
                return 0;
            }

            let Ok(listener) = bind_abstract(&name) else {
                return -2;
            };

            serve_incoming_multiplexed(
                std::iter::from_fn(move || loop {
                    match listener.accept() {
                        Ok((s, _)) if verify_shell_peer(&s) => return Some(Ok(s)),
                        Ok(_) => continue,
                        Err(e) => return Some(Err(e)),
                    }
                }),
                &mut handler,
            );
            0
        }))
        .unwrap_or(-99)
    }

    fn send_video_packet(packet: &VideoPacket) -> i32 {
        let Ok(encoded) = packet.encode() else {
            return -2;
        };
        match VIDEO_STREAM.lock() {
            Ok(mut guard) => {
                if let Some(stream) = guard.as_mut()
                    && stream.write_all(&encoded).is_ok()
                {
                    0
                } else {
                    *guard = None;
                    -3
                }
            }
            Err(_) => -3,
        }
    }

    /// Drain encoded output for a slice and forward it over the video socket.
    /// Returns 0 (keep going), 1 (client gone) or -1 (error).
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeLogicalSize<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
    ) -> jni::sys::jintArray {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (width, height) = crate::display::logical_size(&mut env);
            let Ok(array) = env.new_int_array(2) else {
                return std::ptr::null_mut();
            };
            if env.set_int_array_region(&array, 0, &[width, height]).is_err() {
                return std::ptr::null_mut();
            }
            array.into_raw()
        }))
        .unwrap_or(std::ptr::null_mut())
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeCreateDisplay<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        name: JString<'local>,
        phys_width: jint,
        phys_height: jint,
        width: jint,
        height: jint,
        surface: JObject<'local>,
    ) -> jni::sys::jobject {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Ok(name) = env.get_string(&name) else {
                return std::ptr::null_mut();
            };
            let name: String = name.into();
            match crate::display::create(
                &mut env,
                &name,
                phys_width,
                phys_height,
                width,
                height,
                &surface,
            ) {
                Ok(display) => display.into_raw(),
                Err(_) => std::ptr::null_mut(),
            }
        }))
        .unwrap_or(std::ptr::null_mut())
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeDestroyDisplay<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        display: JObject<'local>,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = crate::display::destroy(&mut env, &display);
        }));
    }

    /// Create an H.264 encoder and wire its input surface to the requested
    /// capture target (mirrored display, new virtual display, or camera).
    #[allow(clippy::too_many_arguments)]
    fn start_ndk_video<'local>(
        env: &mut JNIEnv<'local>,
        width: i32,
        height: i32,
        bitrate: i32,
        fps: i32,
        request: VideoTargetRequest,
        config_key: String,
    ) -> Result<(), String> {
        // SAFETY: handles are checked; the codec stays owned by NDK_VIDEO.
        unsafe {
            let mime = c"video/avc";
            let codec = AMediaCodec_createEncoderByType(mime.as_ptr());
            if codec.is_null() {
                return Err("no H.264 encoder".to_owned());
            }
            let format = AMediaFormat_new();
            AMediaFormat_setString(format, c"mime".as_ptr(), mime.as_ptr());
            AMediaFormat_setInt32(format, c"width".as_ptr(), width);
            AMediaFormat_setInt32(format, c"height".as_ptr(), height);
            AMediaFormat_setInt32(format, c"bitrate".as_ptr(), bitrate);
            AMediaFormat_setInt32(format, c"frame-rate".as_ptr(), fps);
            AMediaFormat_setInt32(format, c"i-frame-interval".as_ptr(), 2);
            AMediaFormat_setInt64(format, c"repeat-previous-frame-after".as_ptr(), 100_000);
            AMediaFormat_setInt32(format, c"color-format".as_ptr(), COLOR_FORMAT_SURFACE);
            let code = AMediaCodec_configure(
                codec,
                format,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                CONFIGURE_FLAG_ENCODE,
            );
            AMediaFormat_delete(format);
            if code != 0 {
                AMediaCodec_delete(codec);
                return Err(format!("encoder configure failed: {code}"));
            }
            let mut window: *mut ANativeWindow = std::ptr::null_mut();
            if AMediaCodec_createInputSurface(codec, &mut window) != 0
                || window.is_null()
                || AMediaCodec_start(codec) != 0
            {
                AMediaCodec_delete(codec);
                return Err("encoder surface/start failed".to_owned());
            }
            let surface_raw = ANativeWindow_toSurface(env.get_native_interface(), window);
            if surface_raw.is_null() {
                AMediaCodec_stop(codec);
                AMediaCodec_delete(codec);
                return Err("could not wrap the encoder surface".to_owned());
            }
            let surface = JObject::from_raw(surface_raw);
            let target = match request {
                VideoTargetRequest::Display {
                    display_id,
                    phys_width,
                    phys_height,
                    layer_stack,
                } => {
                    let display = match crate::display::create_for_display(
                        env,
                        "box-mirror-ndk",
                        phys_width,
                        phys_height,
                        width,
                        height,
                        &surface,
                        display_id,
                        layer_stack,
                    ) {
                        Ok(display) => display,
                        Err(error) => {
                            AMediaCodec_stop(codec);
                            AMediaCodec_delete(codec);
                            return Err(error);
                        }
                    };
                    let display = match env.new_global_ref(display) {
                        Ok(display) => display,
                        Err(error) => {
                            AMediaCodec_stop(codec);
                            AMediaCodec_delete(codec);
                            return Err(error.to_string());
                        }
                    };
                    crate::jni_input::set_target_display_id(display_id);
                    VideoTarget::Display(display)
                }
                VideoTargetRequest::NewVirtualDisplay { dpi } => {
                    match crate::display::create_virtual_display(
                        env, width, height, dpi, &surface,
                    ) {
                        Ok(display_id) => {
                            eprintln!(
                                "box-agent: new virtual display {display_id} ({width}x{height} @ {dpi}dpi)"
                            );
                            crate::jni_input::set_target_display_id(display_id);
                        }
                        Err(error) => {
                            AMediaCodec_stop(codec);
                            AMediaCodec_delete(codec);
                            return Err(error);
                        }
                    }
                    VideoTarget::NewVirtualDisplay
                }
                VideoTargetRequest::Camera { facing } => {
                    if let Err(error) = crate::display::start_camera(env, &surface, &facing) {
                        AMediaCodec_stop(codec);
                        AMediaCodec_delete(codec);
                        return Err(error);
                    }
                    crate::jni_input::set_target_display_id(0);
                    VideoTarget::Camera
                }
            };
            if let Ok(mut guard) = NDK_VIDEO.lock() {
                *guard = Some(NdkVideo {
                    codec,
                    width,
                    height,
                    target,
                    config_key,
                    started: None,
                });
            }
            Ok(())
        }
    }

    fn stop_ndk_video(env: &mut JNIEnv<'_>) {
        let video = NDK_VIDEO.lock().ok().and_then(|mut guard| guard.take());
        if let Some(video) = video {
            // SAFETY: we own the codec once it is taken out of the mutex.
            unsafe {
                AMediaCodec_stop(video.codec);
                AMediaCodec_delete(video.codec);
            }
            match video.target {
                VideoTarget::Display(display) => {
                    let _ = crate::display::destroy(env, display.as_obj());
                }
                VideoTarget::NewVirtualDisplay => {
                    let _ = crate::display::release_virtual_display(env);
                }
                VideoTarget::Camera => {
                    let _ = crate::display::stop_camera(env);
                }
            }
        }
    }

    /// Drain and forward encoded frames for one slice.
    /// Returns the number of frames sent, or -2 when the client is gone.
    fn drain_video_slice(slice_ms: i32) -> i32 {
        use std::sync::atomic::Ordering;
        let Ok(mut guard) = NDK_VIDEO.lock() else {
            return -1;
        };
        let Some(video) = guard.as_mut() else {
            return -1;
        };
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(slice_ms.max(1) as u64);
        let mut info = NdkBufferInfo::default();
        let mut sent_frames = 0i32;
        while std::time::Instant::now() < deadline {
            // SAFETY: the codec is alive while NDK_VIDEO holds it.
            let index = unsafe { AMediaCodec_dequeueOutputBuffer(video.codec, &mut info, 100_000) };
            if index >= 0 {
                let mut sent = 0;
                if info.size > 0 {
                    let mut size = 0usize;
                    let data = unsafe {
                        AMediaCodec_getOutputBuffer(video.codec, index as usize, &mut size)
                    };
                    let offset = info.offset.max(0) as usize;
                    let encoded_len = info.size.max(0) as usize;
                    if !data.is_null() && encoded_len > 0 && encoded_len <= size {
                        let payload = unsafe {
                            std::slice::from_raw_parts(data.add(offset), encoded_len)
                        }
                        .to_vec();
                        let pts_us = if info.presentation_time_us > 0 {
                            info.presentation_time_us as u64
                        } else {
                            let started =
                                *video.started.get_or_insert_with(std::time::Instant::now);
                            started.elapsed().as_micros() as u64
                        };
                        sent = send_video_packet(&VideoPacket {
                            width: video.width as u16,
                            height: video.height as u16,
                            pts_us,
                            is_config: info.flags & 2 != 0,
                            is_keyframe: info.flags & 1 != 0,
                            payload,
                        });
                    }
                }
                unsafe { AMediaCodec_releaseOutputBuffer(video.codec, index as usize, false) };
                if sent != 0 {
                    return -2;
                }
                sent_frames += 1;
            } else if index != -2 && index != -3 {
                break;
            }
        }
        let _ = Ordering::Relaxed;
        sent_frames
    }

    fn align16(value: i32) -> i32 {
        (value / 16 * 16).max(16)
    }

    /// One 500 ms video slice: restart the encoder when the capture target or
    /// size changed, otherwise drain and forward. False means the client is gone.
    fn video_session(
        env: &mut JNIEnv<'_>,
        max_size: i32,
        config: &box_proto::MirrorVideoConfig,
    ) -> bool {
        let (width, height, request, config_key) = match config.video_source {
            box_proto::VideoSource::Camera => {
                let facing = config
                    .camera_facing
                    .map(box_proto::CameraFacing::as_str)
                    .unwrap_or("")
                    .to_owned();
                let (capture_w, capture_h) = config
                    .camera_size
                    .map(|(w, h)| (w as i32, h as i32))
                    .or_else(|| crate::display::choose_camera_size(env, &facing, max_size))
                    .unwrap_or((1280, 720));
                let width = align16(capture_w);
                let height = align16(capture_h);
                let key = format!("camera:{facing}:{width}x{height}");
                (
                    width,
                    height,
                    VideoTargetRequest::Camera { facing },
                    key,
                )
            }
            box_proto::VideoSource::Display if config.new_display.is_some() => {
                let new_display = config.new_display.unwrap();
                let main = crate::display::info(env, 0);
                let (display_w, display_h) = new_display
                    .size()
                    .map(|(w, h)| (w as i32, h as i32))
                    .unwrap_or_else(|| {
                        main.as_ref()
                            .map(|info| (info.width, info.height))
                            .unwrap_or((1080, 2340))
                    });
                let dpi = new_display
                    .dpi
                    .map(|dpi| dpi as i32)
                    .or_else(|| main.as_ref().map(|info| info.dpi).filter(|dpi| *dpi > 1))
                    .unwrap_or(420);
                let width = align16(display_w);
                let height = align16(display_h);
                let key = format!("new:{width}x{height}@{dpi}");
                (
                    width,
                    height,
                    VideoTargetRequest::NewVirtualDisplay { dpi },
                    key,
                )
            }
            box_proto::VideoSource::Display => {
                let requested_id = config.display_id.unwrap_or(0);
                let info = crate::display::info(env, requested_id).or_else(|| {
                    if requested_id != 0 {
                        eprintln!(
                            "box-agent: display {requested_id} not found; falling back to display 0"
                        );
                    }
                    crate::display::info(env, 0)
                });
                let (phys_width, phys_height, layer_stack, display_id) = match info {
                    Some(info) => (info.width, info.height, info.layer_stack, info.id),
                    None => (1080, 2340, 0, 0),
                };
                let Ok((scaled_w, scaled_h)) = box_proto::scale_image_for_max_size(
                    phys_width as u16,
                    phys_height as u16,
                    max_size.max(1) as u16,
                ) else {
                    return false;
                };
                // Hardware encoders reject odd/non-aligned sizes (469 px failed).
                let width = align16(i32::from(scaled_w));
                let height = align16(i32::from(scaled_h));
                let key = format!(
                    "display:{display_id}:{width}x{height}@{phys_width}x{phys_height}:{layer_stack}"
                );
                (
                    width,
                    height,
                    VideoTargetRequest::Display {
                        display_id,
                        phys_width,
                        phys_height,
                        layer_stack,
                    },
                    key,
                )
            }
        };
        let restart = NDK_VIDEO
            .lock()
            .map(|guard| {
                guard
                    .as_ref()
                    .is_none_or(|video| video.config_key != config_key)
            })
            .unwrap_or(true);
        if restart {
            stop_ndk_video(env);
            if let Err(error) =
                start_ndk_video(env, width, height, 4_000_000, 30, request, config_key)
            {
                eprintln!("box-agent: video session failed for {width}x{height}: {error}");
                std::thread::sleep(std::time::Duration::from_millis(150));
                return true;
            }
        }
        drain_video_slice(500) >= 0
    }

    /// Video loop: accept clients and encode with the Rust NDK path.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeVideoLoop<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        vid_socket: JString<'local>,
        max_size: jint,
        video_config: JString<'local>,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Ok(name) = env.get_string(&vid_socket) else {
                return;
            };
            let name: String = name.into();
            let config_raw: String = env
                .get_string(&video_config)
                .map(Into::into)
                .unwrap_or_default();
            let config = match box_proto::MirrorVideoConfig::parse(&config_raw) {
                Ok(config) => config,
                Err(error) => {
                    eprintln!("box-agent: invalid video config: {error}");
                    box_proto::MirrorVideoConfig::default()
                }
            };
            let Ok(listener) = bind_abstract(&name) else {
                return;
            };
            loop {
                let stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) if verify_shell_peer(&stream) => break stream,
                        Ok(_) => continue,
                        Err(_) => return,
                    }
                };
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(5)));
                if let Ok(mut guard) = VIDEO_STREAM.lock() {
                    *guard = Some(stream);
                }
                while video_session(&mut env, max_size, &config) {}
            }
        }));
    }

    fn send_audio_packet(packet: &AudioPacket) -> bool {
        let Ok(encoded) = packet.encode() else {
            return false;
        };
        match AUDIO_STREAM.lock() {
            Ok(mut guard) => {
                if let Some(stream) = guard.as_mut()
                    && stream.write_all(&encoded).is_ok()
                {
                    true
                } else {
                    *guard = None;
                    false
                }
            }
            Err(_) => false,
        }
    }

    /// Capture the microphone with AAudio and stream PCM16 to the audio client.
    fn capture_audio() {
        // Playback (downlink) capture is served by the Java audio path, not the mic.
        if AUDIO_DIRECTION.load(std::sync::atomic::Ordering::Acquire)
            != box_proto::AudioDirection::Uplink as u8
        {
            return;
        }
        // SAFETY: handles are checked and released on every path.
        unsafe {
            let mut builder: *mut AAudioStreamBuilder = std::ptr::null_mut();
            let mut code = AAudio_createStreamBuilder(&mut builder);
            if code != AAUDIO_OK || builder.is_null() {
                return;
            }
            AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_INPUT);
            AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_I16);
            AAudioStreamBuilder_setChannelCount(builder, 2);
            AAudioStreamBuilder_setSampleRate(builder, 48_000);
            AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
            let mut stream: *mut AAudioStream = std::ptr::null_mut();
            code = AAudioStreamBuilder_openStream(builder, &mut stream);
            AAudioStreamBuilder_delete(builder);
            if code != AAUDIO_OK || stream.is_null() {
                return;
            }
            if AAudioStream_requestStart(stream) != AAUDIO_OK {
                AAudioStream_close(stream);
                return;
            }
            let started = std::time::Instant::now();
            let mut pcm = vec![0i16; 1024];
            loop {
                let frames = AAudioStream_read(
                    stream,
                    pcm.as_mut_ptr().cast(),
                    pcm.len() as i32,
                    500_000_000,
                );
                if frames <= 0 {
                    break;
                }
                let payload = std::slice::from_raw_parts(
                    pcm.as_ptr().cast::<u8>(),
                    frames as usize * 2 * std::mem::size_of::<i16>(),
                )
                .to_vec();
                let packet = AudioPacket {
                    sample_rate: 48_000,
                    channels: 2,
                    pts_us: started.elapsed().as_micros() as u64,
                    payload,
                };
                if !send_audio_packet(&packet) {
                    break;
                }
            }
            AAudioStream_requestStop(stream);
            AAudioStream_close(stream);
        }
    }

    fn start_audio_capture() {
        use std::sync::atomic::Ordering;
        if AUDIO_CAPTURE_RUNNING.swap(true, Ordering::AcqRel) {
            return;
        }
        let spawned = thread::Builder::new()
            .name("box-audio-ndk".into())
            .spawn(|| {
                capture_audio();
                AUDIO_CAPTURE_RUNNING.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            AUDIO_CAPTURE_RUNNING.store(false, Ordering::Release);
        }
    }

    /// Audio loop: accept clients and capture with AAudio (no Java media).
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeAudioLoop<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        aud_socket: JString<'local>,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Ok(name) = env.get_string(&aud_socket) else {
                return;
            };
            let name: String = name.into();
            let Ok(listener) = bind_abstract(&name) else {
                return;
            };
            loop {
                let stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) if verify_shell_peer(&stream) => break stream,
                        Ok(_) => continue,
                        Err(_) => return,
                    }
                };
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(5)));
                if let Ok(mut guard) = AUDIO_STREAM.lock() {
                    *guard = Some(stream);
                }
                start_audio_capture();
            }
        }));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_bizbox_boxagent_Server_nativeSendAudioFrame<'local>(
        env: JNIEnv<'local>,
        _class: JClass<'local>,
        sample_rate: jint,
        channels: jint,
        pts_us: jlong,
        data: JByteArray<'local>,
    ) -> jint {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Ok(payload) = env.convert_byte_array(data) else {
                return -1;
            };
            let pkt = AudioPacket {
                sample_rate: sample_rate as u32,
                channels: channels as u8,
                pts_us: pts_us as u64,
                payload,
            };
            let Ok(encoded) = pkt.encode() else {
                return -2;
            };
            match AUDIO_STREAM.lock() {
                Ok(mut guard) => {
                    if let Some(stream) = guard.as_mut()
                        && stream.write_all(&encoded).is_ok()
                    {
                        0
                    } else {
                        *guard = None;
                        -3
                    }
                }
                Err(_) => -3,
            }
        }))
        .unwrap_or(-99)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;
    use std::thread;

    #[derive(Default)]
    struct MockHandler {
        power_events: Vec<DisplayPowerMode>,
        clipboard_events: Vec<(String, bool)>,
        touch_events: Vec<(TouchAction, u64, i32, i32)>,
        key_events: Vec<i32>,
        uhid_events: Vec<(String, box_proto::HidDeviceKind, Vec<u8>)>,
        fail_uhid_create: bool,
        fail_uhid_input: bool,
        audio_configs: Vec<(box_proto::AudioDirection, box_proto::AudioCodec, u32, u8)>,
        fail_audio_config: bool,
        resolved_apps: Vec<String>,
        fail_resolve_app: bool,
        keep_active_count: usize,
        fail_keep_active: bool,
        injected_texts: Vec<String>,
        fail_inject_text: bool,
    }

    impl ControlHandler for MockHandler {
        fn set_display_power(&mut self, mode: DisplayPowerMode) -> Result<(), String> {
            self.power_events.push(mode);
            Ok(())
        }
        fn set_clipboard(&mut self, text: &str, paste: bool) -> Result<(), String> {
            self.clipboard_events.push((text.to_owned(), paste));
            Ok(())
        }
        fn get_clipboard(&mut self) -> Result<String, String> {
            Ok(self
                .clipboard_events
                .last()
                .map(|(t, _)| t.clone())
                .unwrap_or_default())
        }
        fn inject_touch(&mut self, action: TouchAction, pointer_id: u64, x: i32, y: i32) -> Result<(), String> {
            self.touch_events.push((action, pointer_id, x, y));
            Ok(())
        }
        fn inject_key(&mut self, keycode: i32) -> Result<(), String> {
            self.key_events.push(keycode);
            Ok(())
        }
        fn inject_key_meta(&mut self, keycode: i32, _metastate: i32) -> Result<(), String> {
            self.key_events.push(keycode);
            Ok(())
        }
        fn inject_scroll(&mut self, _x: i32, _y: i32, _hscroll: i32, _vscroll: i32) -> Result<(), String> {
            Ok(())
        }
        fn inject_mouse(&mut self, _action: MouseAction, _buttons: u32, _x: i32, _y: i32) -> Result<(), String> {
            Ok(())
        }
        fn get_ui_tree(&mut self) -> Result<String, String> {
            Ok("[{\"text\":\"ok\"}]".to_owned())
        }
        fn get_ui_tree_bin(&mut self) -> Result<Vec<u8>, String> {
            Ok(vec![0, 0])
        }
        fn get_ui_delta(&mut self, base_seq: u64) -> Result<ControlMsg, String> {
            Ok(ControlMsg::UiDelta(
                format!("mock-delta-{base_seq}").into_bytes(),
            ))
        }
        fn get_ui_events(&mut self, since: u64) -> Result<Vec<u8>, String> {
            Ok(format!("mock-events-{since}").into_bytes())
        }
        fn exec_shell(&mut self, cmd: &str) -> Result<String, String> {
            Ok(format!("mock:{cmd}"))
        }
        fn find_ui_node(&mut self, query: &str) -> Result<String, String> {
            Ok(format!("[{{\"text\":\"{query}\"}}]"))
        }
        fn get_frame(&mut self, _max_size: u16, _format: FrameFormat, _quality: u8) -> Result<(u16, u16, Vec<u8>), String> {
            Ok((720, 1560, vec![0xFF, 0xD8, 0xFF]))
        }
        fn list_displays(&mut self) -> Result<Vec<box_proto::DisplayDescriptor>, String> {
            Ok(vec![box_proto::DisplayDescriptor {
                id: 0,
                width: 1080,
                height: 2340,
                dpi: 440,
                rotation: 0,
                kind: "internal".to_owned(),
                name: "Built-in Screen".to_owned(),
            }])
        }
        fn create_uhid(&mut self, kind: box_proto::HidDeviceKind) -> Result<(), String> {
            if self.fail_uhid_create {
                return Err("mock uhid create failure".to_owned());
            }
            self.uhid_events.push(("create".to_owned(), kind, Vec::new()));
            Ok(())
        }
        fn destroy_uhid(&mut self, kind: box_proto::HidDeviceKind) -> Result<(), String> {
            self.uhid_events.push(("destroy".to_owned(), kind, Vec::new()));
            Ok(())
        }
        fn uhid_input(
            &mut self,
            kind: box_proto::HidDeviceKind,
            report: &[u8],
        ) -> Result<(), String> {
            if self.fail_uhid_input {
                return Err("mock uhid input failure".to_owned());
            }
            self.uhid_events
                .push(("input".to_owned(), kind, report.to_vec()));
            Ok(())
        }
        fn set_audio_config(
            &mut self,
            direction: box_proto::AudioDirection,
            codec: box_proto::AudioCodec,
            sample_rate: u32,
            channels: u8,
        ) -> Result<(), String> {
            if self.fail_audio_config {
                return Err("mock audio config failure".to_owned());
            }
            self.audio_configs
                .push((direction, codec, sample_rate, channels));
            Ok(())
        }
        fn resolve_app(&mut self, name: &str) -> Result<String, String> {
            if self.fail_resolve_app {
                return Err("mock resolve app failure".to_owned());
            }
            self.resolved_apps.push(name.to_owned());
            Ok(format!("mock:{name}"))
        }
        fn keep_active(&mut self) -> Result<(), String> {
            if self.fail_keep_active {
                return Err("mock keep active failure".to_owned());
            }
            self.keep_active_count += 1;
            Ok(())
        }
        fn inject_text(&mut self, text: &str) -> Result<(), String> {
            if self.fail_inject_text {
                return Err("mock inject text failure".to_owned());
            }
            self.injected_texts.push(text.to_owned());
            Ok(())
        }
    }

    #[test]
    fn event_buffer_keeps_a_bounded_journal() {
        let mut buffer = UiEventBuffer::new(2);
        buffer.push(0x20, 10, "pkg", "Button", "one");
        buffer.push(0x800, 10, "pkg", "TextView", "two");
        assert_eq!(buffer.seq(), 2);
        assert_eq!(buffer.since(0).len(), 2);
        assert_eq!(buffer.since(1)[0].text, "two");
        buffer.push(0x4, 11, "pkg", "EditText", "three");
        assert_eq!(buffer.since(0).len(), 2, "oldest event is evicted");
        assert_eq!(buffer.since(0)[1].text, "three");
    }

    #[test]
    fn dispatches_ui_event_requests() {
        let mut handler = MockHandler::default();
        let (reply, shutdown) =
            dispatch_control_msg(ControlMsg::GetUiEvents { since: 4 }, &mut handler).unwrap();
        assert_eq!(
            reply,
            Some(ControlMsg::UiEvents(b"mock-events-4".to_vec()))
        );
        assert!(!shutdown);
    }

    #[test]
    fn snapshot_cache_produces_deltas_and_evicts() {
        let mut cache = UiDeltaCache::new(2);
        let first = box_proto::BoxLensSnapshot::default();
        let seq1 = cache.store(first.clone());
        let mut second = first.clone();
        second.nodes.push(box_proto::BoxLensNode {
            text: "next".to_owned(),
            enabled: true,
            visible: true,
            ..box_proto::BoxLensNode::default()
        });
        let seq2 = cache.store(second.clone());
        assert_eq!((seq1, seq2), (1, 2));
        let delta = cache.delta_since(seq1, second.clone()).unwrap();
        assert_eq!((delta.base_seq, delta.seq), (seq1, seq1 + 1));
        assert_eq!(delta.old_count, 0);
        assert_eq!(delta.new_count, 1);
        // The applied delta caches the current snapshot under seq1 + 1.
        assert!(cache.delta_since(seq1 + 1, second.clone()).is_some());
        // The third store evicts the oldest entry.
        cache.store(second.clone());
        cache.store(second.clone());
        assert!(cache.delta_since(seq1, second).is_none());
    }

    #[test]
    fn dispatches_display_list_requests() {
        let mut handler = MockHandler::default();
        let (reply, shutdown) =
            dispatch_control_msg(ControlMsg::ListDisplays, &mut handler).unwrap();
        assert_eq!(
            reply,
            Some(ControlMsg::DisplayList(vec![box_proto::DisplayDescriptor {
                id: 0,
                width: 1080,
                height: 2340,
                dpi: 440,
                rotation: 0,
                kind: "internal".to_owned(),
                name: "Built-in Screen".to_owned(),
            }]))
        );
        assert!(!shutdown);
    }

    #[test]
    fn dispatches_ui_delta_requests() {
        let mut handler = MockHandler::default();
        let (reply, shutdown) =
            dispatch_control_msg(ControlMsg::GetUiDelta { base_seq: 7 }, &mut handler).unwrap();
        assert_eq!(reply, Some(ControlMsg::UiDelta(b"mock-delta-7".to_vec())));
        assert!(!shutdown);
    }

    #[test]
    fn control_loop_handles_ping_power_clipboard_touch_key_and_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut handler = MockHandler::default();
            let shutdown = serve_client(&mut sock, &mut handler).unwrap();
            assert!(shutdown);
            handler
        });

        let mut client = TcpStream::connect(addr).unwrap();
        write_frame(&mut client, &ControlMsg::Ping(7)).unwrap();
        assert_eq!(read_frame(&mut client).unwrap(), ControlMsg::Pong(7));

        write_frame(&mut client, &ControlMsg::SetDisplayPower(DisplayPowerMode::Off)).unwrap();
        assert_eq!(read_frame(&mut client).unwrap(), ControlMsg::Pong(0));

        write_frame(
            &mut client,
            &ControlMsg::SetClipboard {
                text: "Mới bắt đầu Creator Studio Bizbox!".to_owned(),
                paste: true,
            },
        )
        .unwrap();
        assert_eq!(read_frame(&mut client).unwrap(), ControlMsg::Pong(0));

        write_frame(
            &mut client,
            &ControlMsg::InjectTouch {
                action: TouchAction::Down,
                pointer_id: 1,
                x: 540,
                y: 1200,
            },
        )
        .unwrap();
        assert_eq!(read_frame(&mut client).unwrap(), ControlMsg::Pong(0));

        write_frame(&mut client, &ControlMsg::InjectKey { keycode: 4 }).unwrap();
        assert_eq!(read_frame(&mut client).unwrap(), ControlMsg::Pong(0));

        write_frame(&mut client, &ControlMsg::Shutdown).unwrap();
        assert_eq!(read_frame(&mut client).unwrap(), ControlMsg::Pong(u64::MAX));

        let handler = srv.join().unwrap();
        assert_eq!(handler.power_events, vec![DisplayPowerMode::Off]);
        assert_eq!(
            handler.clipboard_events,
            vec![("Mới bắt đầu Creator Studio Bizbox!".to_owned(), true)]
        );
        assert_eq!(handler.touch_events, vec![(TouchAction::Down, 1, 540, 1200)]);
        assert_eq!(handler.key_events, vec![4]);
    }

    #[test]
    fn multiplexed_clients_do_not_block_each_other() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            let mut handler = MockHandler::default();
            serve_incoming_multiplexed(
                std::iter::from_fn(move || Some(listener.accept().map(|(s, _)| s))),
                &mut handler,
            );
            handler
        });

        // Client 1 stays open idle (simulating box-mirror)
        let mut c1 = TcpStream::connect(addr).unwrap();
        write_frame(&mut c1, &ControlMsg::Ping(1)).unwrap();
        assert_eq!(read_frame(&mut c1).unwrap(), ControlMsg::Pong(1));

        // Client 2 connects concurrently (simulating box-device-mcp / cli)
        let mut c2 = TcpStream::connect(addr).unwrap();
        write_frame(&mut c2, &ControlMsg::Ping(42)).unwrap();
        assert_eq!(read_frame(&mut c2).unwrap(), ControlMsg::Pong(42));
        write_frame(&mut c2, &ControlMsg::InjectKeyFast { keycode: 3 }).unwrap();
        write_frame(&mut c2, &ControlMsg::Ping(43)).unwrap();
        assert_eq!(read_frame(&mut c2).unwrap(), ControlMsg::Pong(43));

        // Client 1 still works and shuts down server
        write_frame(&mut c1, &ControlMsg::Shutdown).unwrap();
        assert_eq!(read_frame(&mut c1).unwrap(), ControlMsg::Pong(u64::MAX));

        let handler = srv.join().unwrap();
        assert_eq!(handler.key_events, vec![3]);
    }

    #[test]
    fn dispatches_uhid_device_lifecycle_and_input() {
        use box_proto::HidDeviceKind;

        let mut handler = MockHandler::default();
        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::UhidCreate {
                kind: HidDeviceKind::Keyboard,
            },
            &mut handler,
        )
        .unwrap();
        assert_eq!(reply, Some(ControlMsg::Pong(0)));
        assert!(!shutdown);

        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::UhidInput {
                kind: HidDeviceKind::Keyboard,
                report: vec![0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
            },
            &mut handler,
        )
        .unwrap();
        assert_eq!(reply, None);
        assert!(!shutdown);

        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::UhidDestroy {
                kind: HidDeviceKind::Keyboard,
            },
            &mut handler,
        )
        .unwrap();
        assert_eq!(reply, Some(ControlMsg::Pong(0)));
        assert!(!shutdown);

        assert_eq!(
            handler.uhid_events,
            vec![
                ("create".to_owned(), HidDeviceKind::Keyboard, Vec::new()),
                (
                    "input".to_owned(),
                    HidDeviceKind::Keyboard,
                    vec![0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00]
                ),
                ("destroy".to_owned(), HidDeviceKind::Keyboard, Vec::new()),
            ]
        );
    }

    #[test]
    fn uhid_create_errors_propagate_but_input_errors_are_swallowed() {
        use box_proto::HidDeviceKind;

        let mut handler = MockHandler {
            fail_uhid_create: true,
            fail_uhid_input: true,
            ..Default::default()
        };
        let error = dispatch_control_msg(
            ControlMsg::UhidCreate {
                kind: HidDeviceKind::Mouse,
            },
            &mut handler,
        )
        .unwrap_err();
        assert_eq!(error, "mock uhid create failure");

        assert!(!needs_reply(&ControlMsg::UhidInput {
            kind: HidDeviceKind::Mouse,
            report: vec![1, 2, 3, 4, 5],
        }));
        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::UhidInput {
                kind: HidDeviceKind::Mouse,
                report: vec![1, 2, 3, 4, 5],
            },
            &mut handler,
        )
        .unwrap();
        assert_eq!(reply, None);
        assert!(!shutdown);
    }

    #[test]
    fn dispatches_audio_config_and_replies_pong() {
        use box_proto::{AudioCodec, AudioDirection};

        let mut handler = MockHandler::default();
        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::AudioConfig {
                direction: AudioDirection::Uplink,
                codec: AudioCodec::Pcm16,
                sample_rate: 48_000,
                channels: 2,
            },
            &mut handler,
        )
        .unwrap();
        assert_eq!(reply, Some(ControlMsg::Pong(0)));
        assert!(!shutdown);
        assert_eq!(
            handler.audio_configs,
            vec![(AudioDirection::Uplink, AudioCodec::Pcm16, 48_000, 2)]
        );
        assert!(needs_reply(&ControlMsg::AudioConfig {
            direction: AudioDirection::Uplink,
            codec: AudioCodec::Pcm16,
            sample_rate: 48_000,
            channels: 2,
        }));
    }

    #[test]
    fn audio_config_errors_propagate() {
        use box_proto::{AudioCodec, AudioDirection};

        let mut handler = MockHandler {
            fail_audio_config: true,
            ..Default::default()
        };
        let error = dispatch_control_msg(
            ControlMsg::AudioConfig {
                direction: AudioDirection::Uplink,
                codec: AudioCodec::Pcm16,
                sample_rate: 48_000,
                channels: 2,
            },
            &mut handler,
        )
        .unwrap_err();
        assert_eq!(error, "mock audio config failure");
    }

    #[test]
    fn dispatches_resolve_app_and_replies_with_package() {
        let mut handler = MockHandler::default();
        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::ResolveApp {
                name: "?firefox".to_owned(),
            },
            &mut handler,
        )
        .unwrap();
        assert_eq!(
            reply,
            Some(ControlMsg::AppResolved {
                package: "mock:?firefox".to_owned()
            })
        );
        assert!(!shutdown);
        assert_eq!(handler.resolved_apps, vec!["?firefox".to_owned()]);
        assert!(needs_reply(&ControlMsg::ResolveApp {
            name: "?firefox".to_owned()
        }));
        assert!(!needs_reply(&ControlMsg::AppResolved {
            package: "p".to_owned()
        }));
    }

    #[test]
    fn resolve_app_errors_propagate() {
        let mut handler = MockHandler {
            fail_resolve_app: true,
            ..Default::default()
        };
        let error = dispatch_control_msg(
            ControlMsg::ResolveApp {
                name: "?nope".to_owned(),
            },
            &mut handler,
        )
        .unwrap_err();
        assert_eq!(error, "mock resolve app failure");
    }

    #[test]
    fn dispatches_keep_active_without_a_reply() {
        let mut handler = MockHandler::default();
        let (reply, shutdown) =
            dispatch_control_msg(ControlMsg::KeepActive, &mut handler).unwrap();
        assert_eq!(reply, None);
        assert!(!shutdown);
        assert_eq!(handler.keep_active_count, 1);
        assert!(!needs_reply(&ControlMsg::KeepActive));

        // Fire-and-forget: handler errors are swallowed.
        let mut failing = MockHandler {
            fail_keep_active: true,
            ..Default::default()
        };
        let (reply, shutdown) =
            dispatch_control_msg(ControlMsg::KeepActive, &mut failing).unwrap();
        assert_eq!(reply, None);
        assert!(!shutdown);
        assert_eq!(failing.keep_active_count, 0);
    }

    #[test]
    fn dispatches_inject_text_without_a_reply() {
        let mut handler = MockHandler::default();
        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::InjectText {
                text: "héllo".to_owned(),
            },
            &mut handler,
        )
        .unwrap();
        assert_eq!(reply, None);
        assert!(!shutdown);
        assert_eq!(handler.injected_texts, vec!["héllo".to_owned()]);
        assert!(!needs_reply(&ControlMsg::InjectText {
            text: "x".to_owned()
        }));

        // Fire-and-forget: handler errors are swallowed.
        let mut failing = MockHandler {
            fail_inject_text: true,
            ..Default::default()
        };
        let (reply, shutdown) = dispatch_control_msg(
            ControlMsg::InjectText {
                text: "x".to_owned(),
            },
            &mut failing,
        )
        .unwrap();
        assert_eq!(reply, None);
        assert!(!shutdown);
        assert!(failing.injected_texts.is_empty());
    }
}
