//! Message and enum definitions for the control channel.

use crate::hid::HidDeviceKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DisplayPowerMode {
    Off = 0,
    On = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TouchAction {
    Down = 0,
    Up = 1,
    Move = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameFormat {
    Jpeg = 0,
    Png = 1,
    Rgba = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioDirection {
    Downlink = 0,
    Uplink = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioCodec {
    Pcm16 = 0,
    Opus = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseAction {
    HoverMove = 0,
    Down = 1,
    Up = 2,
    Move = 3,
}

/// One display reported by the on-device agent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DisplayDescriptor {
    pub id: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: i32,
    pub rotation: i32,
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlMsg {
    Ping(u64),
    Pong(u64),
    SetDisplayPower(DisplayPowerMode),
    SetClipboard { text: String, paste: bool },
    InjectTouch {
        action: TouchAction,
        pointer_id: u64,
        x: i32,
        y: i32,
    },
    InjectKey { keycode: i32 },
    GetUiTree,
    InjectTouchFast {
        action: TouchAction,
        pointer_id: u64,
        x: i32,
        y: i32,
    },
    InjectKeyFast { keycode: i32 },
    UiTreeData(String),
    InjectScroll {
        x: i32,
        y: i32,
        hscroll: i32,
        vscroll: i32,
    },
    InjectKeyMeta { keycode: i32, metastate: i32 },
    DeviceClipboard { seq: u64, text: String },
    FindUiNode { query: String },
    GetFrame {
        max_size: u16,
        format: FrameFormat,
        quality: u8,
    },
    FrameData {
        width: u16,
        height: u16,
        format: FrameFormat,
        data: Vec<u8>,
    },
    AudioConfig {
        direction: AudioDirection,
        codec: AudioCodec,
        sample_rate: u32,
        channels: u8,
    },
    InjectMouse {
        action: MouseAction,
        buttons: u32,
        x: i32,
        y: i32,
    },
    ExecShell { cmd: String },
    ShellOutput { output: String },
    GetUiTreeBin,
    UiTreeBin(Vec<u8>),
    GetClipboard,
    GetUiSnapshot { refresh: bool },
    UiSnapshot(Vec<u8>),
    GetUiDelta { base_seq: u64 },
    UiDelta(Vec<u8>),
    GetUiEvents { since: u64 },
    UiEvents(Vec<u8>),
    /// Act on the first node matching a selector (click, set-text, scroll, ...).
    UiPerform { query: String, action: u32, text: String },
    UiPerformed { ok: bool, node: String },
    ListDisplays,
    DisplayList(Vec<DisplayDescriptor>),
    /// Create a virtual HID device exposed to Android through `/dev/uhid`.
    UhidCreate { kind: HidDeviceKind },
    /// Destroy a virtual HID device previously created with `UhidCreate`.
    UhidDestroy { kind: HidDeviceKind },
    /// Fire-and-forget HID input report for a virtual HID device.
    UhidInput { kind: HidDeviceKind, report: Vec<u8> },
    /// Resolve an installed app to its package name (`?` prefix matches the app name).
    ResolveApp { name: String },
    /// Reply to [`ControlMsg::ResolveApp`].
    AppResolved { package: String },
    /// Signal user activity on the device so the screen does not time out.
    KeepActive,
    /// Type text on the device as key events (used by `--legacy-paste`).
    InjectText { text: String },
    OperationError(String),
    Shutdown,
}
