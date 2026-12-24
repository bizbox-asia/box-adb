//! BoxLens UI protocol (BizBox): multi-window tree snapshots, hierarchy and full
//! node attributes.
//!
//! BoxLens is box-adb's own UI snapshot protocol (brand: **BizBox BoxLens**), served
//! by the Rust `box-agent`. The legacy P5UI v1 payload starts with a 16-bit node
//! count (at most [`BOX_LENS_MAX_NODES`]), so its first byte is never
//! [`BOX_LENS_MARKER`]. A BoxLens payload is:
//!
//! ```text
//! FF 02 | activity (2-byte len + UTF-8) | window count (u8)
//!       | windows...                    | node count (u16) | nodes...
//! ```
//!
//! Window: `id i32 | kind u8 | layer i32 | flags u8 | bounds 4*i32 | title str`.
//! Node: `window_id i32 | parent u16 | depth u16 | actions u32 | bounds 4*i32
//!        | flags u16 | id, text, desc, hint, state_desc, class, package, path (str)`.
//!
//! Snapshots keep the legacy wrapper: `package str | payload`.

use crate::codec::{ProtoError, UiNodeBin, decode_ui_bin};

/// First byte of a BoxLens UI payload; impossible as the high byte of a legacy P5UI count.
pub const BOX_LENS_MARKER: u8 = 0xFF;
pub const BOX_LENS_WIRE_VERSION: u8 = 2;
pub const BOX_LENS_MAX_WINDOWS: usize = 32;
pub const BOX_LENS_MAX_NODES: usize = 400;
pub const BOX_LENS_PARENT_NONE: u16 = u16::MAX;

pub const UI_ACTION_CLICK: u32 = 1 << 0;
pub const UI_ACTION_LONG_CLICK: u32 = 1 << 1;
pub const UI_ACTION_SET_TEXT: u32 = 1 << 2;
pub const UI_ACTION_SCROLL_FORWARD: u32 = 1 << 3;
pub const UI_ACTION_SCROLL_BACKWARD: u32 = 1 << 4;
pub const UI_ACTION_SHOW_ON_SCREEN: u32 = 1 << 5;
pub const UI_ACTION_EXPAND: u32 = 1 << 6;
pub const UI_ACTION_COLLAPSE: u32 = 1 << 7;
pub const UI_ACTION_DISMISS: u32 = 1 << 8;
pub const UI_ACTION_CHECK: u32 = 1 << 9;
pub const UI_ACTION_UNCHECK: u32 = 1 << 10;
pub const UI_ACTION_SELECT: u32 = 1 << 11;
pub const UI_ACTION_FOCUS: u32 = 1 << 12;
pub const UI_ACTION_COPY: u32 = 1 << 13;
pub const UI_ACTION_PASTE: u32 = 1 << 14;
pub const UI_ACTION_CUT: u32 = 1 << 15;

/// Action bits in name order, used by [`ui_action_names`].
pub const UI_ACTION_NAMES: &[(u32, &str)] = &[
    (UI_ACTION_CLICK, "click"),
    (UI_ACTION_LONG_CLICK, "long_click"),
    (UI_ACTION_SET_TEXT, "set_text"),
    (UI_ACTION_SCROLL_FORWARD, "scroll_forward"),
    (UI_ACTION_SCROLL_BACKWARD, "scroll_backward"),
    (UI_ACTION_SHOW_ON_SCREEN, "show_on_screen"),
    (UI_ACTION_EXPAND, "expand"),
    (UI_ACTION_COLLAPSE, "collapse"),
    (UI_ACTION_DISMISS, "dismiss"),
    (UI_ACTION_CHECK, "check"),
    (UI_ACTION_UNCHECK, "uncheck"),
    (UI_ACTION_SELECT, "select"),
    (UI_ACTION_FOCUS, "focus"),
    (UI_ACTION_COPY, "copy"),
    (UI_ACTION_PASTE, "paste"),
    (UI_ACTION_CUT, "cut"),
];

/// Parse an action name (`click`, `long-click`, `set-text`, ...) into its bit.
pub fn parse_ui_action(name: &str) -> Option<u32> {
    let normalized = name.trim().replace('-', "_");
    UI_ACTION_NAMES
        .iter()
        .find(|(_, known)| *known == normalized)
        .map(|(bit, _)| *bit)
}

/// Names of the actions present in `mask`; unknown bits are ignored.
pub fn ui_action_names(mask: u32) -> Vec<&'static str> {
    UI_ACTION_NAMES
        .iter()
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, name)| *name)
        .collect()
}

pub const UI_FLAG_CLICKABLE: u16 = 1 << 0;
pub const UI_FLAG_LONG_CLICKABLE: u16 = 1 << 1;
pub const UI_FLAG_ENABLED: u16 = 1 << 2;
pub const UI_FLAG_FOCUSABLE: u16 = 1 << 3;
pub const UI_FLAG_FOCUSED: u16 = 1 << 4;
pub const UI_FLAG_SELECTED: u16 = 1 << 5;
pub const UI_FLAG_CHECKABLE: u16 = 1 << 6;
pub const UI_FLAG_CHECKED: u16 = 1 << 7;
pub const UI_FLAG_SCROLLABLE: u16 = 1 << 8;
pub const UI_FLAG_EDITABLE: u16 = 1 << 9;
pub const UI_FLAG_PASSWORD: u16 = 1 << 10;
pub const UI_FLAG_VISIBLE: u16 = 1 << 11;

pub const UI_WINDOW_APPLICATION: u8 = 0;
pub const UI_WINDOW_INPUT_METHOD: u8 = 1;
pub const UI_WINDOW_SYSTEM: u8 = 2;
pub const UI_WINDOW_ACCESSIBILITY_OVERLAY: u8 = 3;
pub const UI_WINDOW_OTHER: u8 = 4;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoxLensWindow {
    pub id: i32,
    pub kind: u8,
    pub layer: i32,
    pub active: bool,
    pub focused: bool,
    pub bounds: [i32; 4],
    pub title: String,
}

impl BoxLensWindow {
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            UI_WINDOW_APPLICATION => "application",
            UI_WINDOW_INPUT_METHOD => "input_method",
            UI_WINDOW_SYSTEM => "system",
            UI_WINDOW_ACCESSIBILITY_OVERLAY => "accessibility_overlay",
            _ => "other",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoxLensNode {
    pub id: String,
    pub text: String,
    pub desc: String,
    pub hint: String,
    pub state_desc: String,
    pub class: String,
    pub package: String,
    pub path: String,
    pub window_id: i32,
    pub parent: u16,
    pub depth: u16,
    pub actions: u32,
    pub bounds: [i32; 4],
    pub clickable: bool,
    pub long_clickable: bool,
    pub enabled: bool,
    pub focusable: bool,
    pub focused: bool,
    pub selected: bool,
    pub checkable: bool,
    pub checked: bool,
    pub scrollable: bool,
    pub editable: bool,
    pub password: bool,
    pub visible: bool,
}

impl BoxLensNode {
    /// Upgrade a v1 node. Unknown flags keep the historic consumer defaults
    /// (`enabled` and `visible` were assumed true) and no hierarchy is invented.
    pub fn from_v1(node: UiNodeBin) -> Self {
        Self {
            id: node.id,
            text: node.text,
            desc: node.desc,
            clickable: node.clickable,
            enabled: true,
            visible: true,
            parent: BOX_LENS_PARENT_NONE,
            bounds: node.bounds,
            ..Self::default()
        }
    }

    pub fn flags(&self) -> u16 {
        let flags = [
            (UI_FLAG_CLICKABLE, self.clickable),
            (UI_FLAG_LONG_CLICKABLE, self.long_clickable),
            (UI_FLAG_ENABLED, self.enabled),
            (UI_FLAG_FOCUSABLE, self.focusable),
            (UI_FLAG_FOCUSED, self.focused),
            (UI_FLAG_SELECTED, self.selected),
            (UI_FLAG_CHECKABLE, self.checkable),
            (UI_FLAG_CHECKED, self.checked),
            (UI_FLAG_SCROLLABLE, self.scrollable),
            (UI_FLAG_EDITABLE, self.editable),
            (UI_FLAG_PASSWORD, self.password),
            (UI_FLAG_VISIBLE, self.visible),
        ];
        flags
            .into_iter()
            .fold(0, |mask, (bit, on)| if on { mask | bit } else { mask })
    }

    pub fn apply_flags(&mut self, flags: u16) {
        self.clickable = flags & UI_FLAG_CLICKABLE != 0;
        self.long_clickable = flags & UI_FLAG_LONG_CLICKABLE != 0;
        self.enabled = flags & UI_FLAG_ENABLED != 0;
        self.focusable = flags & UI_FLAG_FOCUSABLE != 0;
        self.focused = flags & UI_FLAG_FOCUSED != 0;
        self.selected = flags & UI_FLAG_SELECTED != 0;
        self.checkable = flags & UI_FLAG_CHECKABLE != 0;
        self.checked = flags & UI_FLAG_CHECKED != 0;
        self.scrollable = flags & UI_FLAG_SCROLLABLE != 0;
        self.editable = flags & UI_FLAG_EDITABLE != 0;
        self.password = flags & UI_FLAG_PASSWORD != 0;
        self.visible = flags & UI_FLAG_VISIBLE != 0;
    }

    /// Text safe to show: password fields never expose their contents.
    pub fn display_text(&self) -> &str {
        if self.password {
            "<password>"
        } else {
            &self.text
        }
    }

    pub fn display_hint(&self) -> &str {
        if self.password { "" } else { &self.hint }
    }

    /// Project onto the v1 node shape (used by older consumers and deltas).
    /// Password text is redacted.
    pub fn to_v1(&self) -> UiNodeBin {
        UiNodeBin {
            id: self.id.clone(),
            text: self.display_text().to_owned(),
            desc: self.desc.clone(),
            clickable: self.clickable,
            bounds: self.bounds,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoxLensSnapshot {
    pub active_package: Option<String>,
    pub activity: Option<String>,
    pub windows: Vec<BoxLensWindow>,
    pub nodes: Vec<BoxLensNode>,
}

impl BoxLensSnapshot {
    /// Clear sensitive text before publishing a snapshot outside the agent.
    pub fn redact_passwords(&mut self) {
        for node in &mut self.nodes {
            if node.password {
                node.text = "<password>".to_owned();
                node.hint.clear();
            }
        }
    }

    pub fn truncated_windows(&self) -> bool {
        self.windows.len() >= BOX_LENS_MAX_WINDOWS
    }

    pub fn truncated_nodes(&self) -> bool {
        self.nodes.len() >= BOX_LENS_MAX_NODES
    }
}

struct BoxLensReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BoxLensReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], ProtoError> {
        if len > self.remaining() {
            return Err(ProtoError::Truncated);
        }
        let out = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, ProtoError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtoError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32, ProtoError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, ProtoError> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn i32(&mut self) -> Result<i32, ProtoError> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn bounds(&mut self) -> Result<[i32; 4], ProtoError> {
        Ok([self.i32()?, self.i32()?, self.i32()?, self.i32()?])
    }

    fn string(&mut self) -> Result<String, ProtoError> {
        let len = self.u16()? as usize;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| ProtoError::InvalidUtf8)
    }

    fn opt_string(&mut self) -> Result<Option<String>, ProtoError> {
        let value = self.string()?;
        Ok((!value.is_empty()).then_some(value))
    }
}

fn read_window(reader: &mut BoxLensReader<'_>) -> Result<BoxLensWindow, ProtoError> {
    let id = reader.i32()?;
    let kind = reader.u8()?;
    let layer = reader.i32()?;
    let flags = reader.u8()?;
    let bounds = reader.bounds()?;
    let title = reader.string()?;
    Ok(BoxLensWindow {
        id,
        kind,
        layer,
        active: flags & 1 != 0,
        focused: flags & 2 != 0,
        bounds,
        title,
    })
}

fn read_node(reader: &mut BoxLensReader<'_>) -> Result<BoxLensNode, ProtoError> {
    let window_id = reader.i32()?;
    let parent = reader.u16()?;
    let depth = reader.u16()?;
    let actions = reader.u32()?;
    let bounds = reader.bounds()?;
    let flags = reader.u16()?;
    let mut node = BoxLensNode {
        id: reader.string()?,
        text: reader.string()?,
        desc: reader.string()?,
        hint: reader.string()?,
        state_desc: reader.string()?,
        class: reader.string()?,
        package: reader.string()?,
        path: reader.string()?,
        window_id,
        parent,
        depth,
        actions,
        bounds,
        ..BoxLensNode::default()
    };
    node.apply_flags(flags);
    Ok(node)
}

fn push_str(out: &mut Vec<u8>, value: &str) -> Result<(), ProtoError> {
    let len = u16::try_from(value.len()).map_err(|_| ProtoError::Oversized(value.len()))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

/// Encode a BoxLens tree payload (without the package wrapper).
pub fn encode_box_lens_tree(
    activity: Option<&str>,
    windows: &[BoxLensWindow],
    nodes: &[BoxLensNode],
) -> Result<Vec<u8>, ProtoError> {
    let mut out = Vec::with_capacity(64 + nodes.len() * 48);
    out.push(BOX_LENS_MARKER);
    out.push(BOX_LENS_WIRE_VERSION);
    push_str(&mut out, activity.unwrap_or(""))?;
    let windows = &windows[..windows.len().min(BOX_LENS_MAX_WINDOWS)];
    out.push(windows.len() as u8);
    for window in windows {
        push_window(&mut out, window)?;
    }
    let nodes = &nodes[..nodes.len().min(BOX_LENS_MAX_NODES)];
    out.extend_from_slice(&(nodes.len() as u16).to_be_bytes());
    for node in nodes {
        push_node(&mut out, node)?;
    }
    Ok(out)
}

fn push_window(out: &mut Vec<u8>, window: &BoxLensWindow) -> Result<(), ProtoError> {
    out.extend_from_slice(&window.id.to_be_bytes());
    out.push(window.kind);
    out.extend_from_slice(&window.layer.to_be_bytes());
    out.push(u8::from(window.active) | (u8::from(window.focused) << 1));
    for bound in window.bounds {
        out.extend_from_slice(&bound.to_be_bytes());
    }
    push_str(out, &window.title)
}

fn push_node(out: &mut Vec<u8>, node: &BoxLensNode) -> Result<(), ProtoError> {
    out.extend_from_slice(&node.window_id.to_be_bytes());
    out.extend_from_slice(&node.parent.to_be_bytes());
    out.extend_from_slice(&node.depth.to_be_bytes());
    out.extend_from_slice(&node.actions.to_be_bytes());
    for bound in node.bounds {
        out.extend_from_slice(&bound.to_be_bytes());
    }
    out.extend_from_slice(&node.flags().to_be_bytes());
    for value in [
        &node.id,
        &node.text,
        &node.desc,
        &node.hint,
        &node.state_desc,
        &node.class,
        &node.package,
        &node.path,
    ] {
        push_str(out, value)?;
    }
    Ok(())
}

/// Decode a BoxLens tree payload; legacy P5UI v1 payloads are upgraded with default attributes.
pub fn decode_box_lens_tree(buf: &[u8]) -> Result<BoxLensSnapshot, ProtoError> {
    if buf.first() != Some(&BOX_LENS_MARKER) {
        let nodes = decode_ui_bin(buf)?
            .into_iter()
            .enumerate()
            .map(|(index, node)| {
                let mut node = BoxLensNode::from_v1(node);
                node.path = index.to_string();
                node
            })
            .collect();
        return Ok(BoxLensSnapshot {
            nodes,
            ..BoxLensSnapshot::default()
        });
    }
    let mut reader = BoxLensReader::new(buf);
    reader.u8()?; // marker
    let version = reader.u8()?;
    if version != BOX_LENS_WIRE_VERSION {
        return Err(ProtoError::UnsupportedUiVersion(version));
    }
    let activity = reader.opt_string()?;
    let window_count = reader.u8()? as usize;
    if window_count > BOX_LENS_MAX_WINDOWS {
        return Err(ProtoError::Oversized(window_count));
    }
    let mut windows = Vec::with_capacity(window_count);
    for _ in 0..window_count {
        windows.push(read_window(&mut reader)?);
    }
    let node_count = reader.u16()? as usize;
    if node_count > BOX_LENS_MAX_NODES {
        return Err(ProtoError::Oversized(node_count));
    }
    let mut nodes = Vec::with_capacity(node_count.min(reader.remaining() / 30));
    for _ in 0..node_count {
        nodes.push(read_node(&mut reader)?);
    }
    Ok(BoxLensSnapshot {
        active_package: None,
        activity,
        windows,
        nodes,
    })
}

/// Decode a BoxLens snapshot (`package str | tree payload`), accepting legacy v1 trees.
pub fn decode_box_lens_snapshot(buf: &[u8]) -> Result<BoxLensSnapshot, ProtoError> {
    let (len, rest) = buf.split_first_chunk::<2>().ok_or(ProtoError::Truncated)?;
    let (package, nodes) = rest
        .split_at_checked(usize::from(u16::from_be_bytes(*len)))
        .ok_or(ProtoError::Truncated)?;
    let package = std::str::from_utf8(package).map_err(|_| ProtoError::InvalidUtf8)?;
    let mut snapshot = decode_box_lens_tree(nodes)?;
    snapshot.active_package = (!package.is_empty()).then(|| package.to_owned());
    Ok(snapshot)
}

/// Encode a BoxLens snapshot (`package str | tree payload`).
pub fn encode_box_lens_snapshot(snapshot: &BoxLensSnapshot) -> Result<Vec<u8>, ProtoError> {
    let package = snapshot.active_package.as_deref().unwrap_or("");
    let len = u16::try_from(package.len()).map_err(|_| ProtoError::Oversized(package.len()))?;
    let mut out = Vec::new();
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(package.as_bytes());
    out.extend(encode_box_lens_tree(
        snapshot.activity.as_deref(),
        &snapshot.windows,
        &snapshot.nodes,
    )?);
    Ok(out)
}


/// Splice delta between two BoxLens snapshots.
///
/// `activity` / `active_package` / `windows` use `Option<Option<_>>`: the outer
/// `None` means "unchanged", `Some(None)` means "cleared". Node metadata is
/// replaced only when present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxLensDelta {
    pub base_seq: u64,
    pub seq: u64,
    pub activity: Option<Option<String>>,
    pub active_package: Option<Option<String>>,
    pub windows: Option<Vec<BoxLensWindow>>,
    pub prefix: usize,
    pub suffix: usize,
    pub old_count: usize,
    pub new_count: usize,
    pub nodes: Vec<BoxLensNode>,
}

pub const BOX_LENS_DELTA_VERSION: u8 = 1;

const UI_DELTA_ACTIVITY: u8 = 1;
const UI_DELTA_PACKAGE: u8 = 2;
const UI_DELTA_WINDOWS: u8 = 4;

/// Encode a splice delta (`version | base_seq | seq | meta | metadata... | splice | nodes`).
pub fn encode_box_lens_delta(delta: &BoxLensDelta) -> Result<Vec<u8>, ProtoError> {
    let mut out = Vec::with_capacity(48 + delta.nodes.len() * 48);
    out.push(BOX_LENS_DELTA_VERSION);
    out.extend_from_slice(&delta.base_seq.to_be_bytes());
    out.extend_from_slice(&delta.seq.to_be_bytes());
    let mut meta = 0u8;
    if delta.activity.is_some() {
        meta |= UI_DELTA_ACTIVITY;
    }
    if delta.active_package.is_some() {
        meta |= UI_DELTA_PACKAGE;
    }
    if delta.windows.is_some() {
        meta |= UI_DELTA_WINDOWS;
    }
    out.push(meta);
    if let Some(activity) = &delta.activity {
        push_str(&mut out, activity.as_deref().unwrap_or(""))?;
    }
    if let Some(package) = &delta.active_package {
        push_str(&mut out, package.as_deref().unwrap_or(""))?;
    }
    if let Some(windows) = &delta.windows {
        if windows.len() > BOX_LENS_MAX_WINDOWS {
            return Err(ProtoError::Oversized(windows.len()));
        }
        out.extend_from_slice(&(windows.len() as u16).to_be_bytes());
        for window in windows {
            push_window(&mut out, window)?;
        }
    }
    for value in [delta.prefix, delta.suffix, delta.old_count, delta.new_count] {
        let value = u32::try_from(value).map_err(|_| ProtoError::Oversized(value))?;
        out.extend_from_slice(&value.to_be_bytes());
    }
    if delta.nodes.len() > BOX_LENS_MAX_NODES {
        return Err(ProtoError::Oversized(delta.nodes.len()));
    }
    out.extend_from_slice(&(delta.nodes.len() as u16).to_be_bytes());
    for node in &delta.nodes {
        push_node(&mut out, node)?;
    }
    Ok(out)
}

/// Decode a splice delta; rejects unknown versions and over-limit counts.
pub fn decode_box_lens_delta(buf: &[u8]) -> Result<BoxLensDelta, ProtoError> {
    let mut reader = BoxLensReader::new(buf);
    let version = reader.u8()?;
    if version != BOX_LENS_DELTA_VERSION {
        return Err(ProtoError::UnsupportedUiVersion(version));
    }
    let base_seq = reader.u64()?;
    let seq = reader.u64()?;
    let meta = reader.u8()?;
    if meta & !(UI_DELTA_ACTIVITY | UI_DELTA_PACKAGE | UI_DELTA_WINDOWS) != 0 {
        return Err(ProtoError::UnknownTag(meta));
    }
    let activity = if meta & UI_DELTA_ACTIVITY != 0 {
        Some(reader.opt_string()?)
    } else {
        None
    };
    let active_package = if meta & UI_DELTA_PACKAGE != 0 {
        Some(reader.opt_string()?)
    } else {
        None
    };
    let windows = if meta & UI_DELTA_WINDOWS != 0 {
        let count = reader.u16()? as usize;
        if count > BOX_LENS_MAX_WINDOWS {
            return Err(ProtoError::Oversized(count));
        }
        let mut windows = Vec::with_capacity(count);
        for _ in 0..count {
            windows.push(read_window(&mut reader)?);
        }
        Some(windows)
    } else {
        None
    };
    let prefix = reader.u32()? as usize;
    let suffix = reader.u32()? as usize;
    let old_count = reader.u32()? as usize;
    let new_count = reader.u32()? as usize;
    let count = reader.u16()? as usize;
    if count > BOX_LENS_MAX_NODES {
        return Err(ProtoError::Oversized(count));
    }
    let mut nodes = Vec::with_capacity(count.min(reader.remaining() / 30));
    for _ in 0..count {
        nodes.push(read_node(&mut reader)?);
    }
    Ok(BoxLensDelta {
        base_seq,
        seq,
        activity,
        active_package,
        windows,
        prefix,
        suffix,
        old_count,
        new_count,
        nodes,
    })
}

/// Splice delta that turns `base` into `current`.
///
/// Metadata fields are included only when they changed, so the receiver keeps
/// its own copy otherwise.
pub fn box_lens_delta_between(
    base: &BoxLensSnapshot,
    current: &BoxLensSnapshot,
    base_seq: u64,
    seq: u64,
) -> BoxLensDelta {
    let old = &base.nodes;
    let new = &current.nodes;
    let shortest = old.len().min(new.len());
    let mut prefix = 0;
    while prefix < shortest && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < shortest - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    BoxLensDelta {
        base_seq,
        seq,
        activity: (base.activity != current.activity).then(|| current.activity.clone()),
        active_package: (base.active_package != current.active_package)
            .then(|| current.active_package.clone()),
        windows: (base.windows != current.windows).then(|| current.windows.clone()),
        prefix,
        suffix,
        old_count: old.len(),
        new_count: new.len(),
        nodes: new[prefix..new.len() - suffix].to_vec(),
    }
}

/// Byte ranges `(offset, length)` of each node inside an encoded BoxLens snapshot.
///
/// Lets a shm reader seek to one node instead of decoding the whole payload.
pub fn box_lens_node_offsets(payload: &[u8]) -> Result<Vec<(u32, u32)>, ProtoError> {
    let mut reader = BoxLensReader::new(payload);
    if payload.first() != Some(&BOX_LENS_MARKER) {
        // Snapshot wrapper: package string before the tree payload.
        let len = u16::from_be_bytes(reader.take(2)?.try_into().unwrap()) as usize;
        reader.take(len)?;
    }
    reader.u8()?; // marker
    let version = reader.u8()?;
    if version != BOX_LENS_WIRE_VERSION {
        return Err(ProtoError::UnsupportedUiVersion(version));
    }
    reader.opt_string()?;
    let window_count = reader.u8()? as usize;
    for _ in 0..window_count {
        read_window(&mut reader)?;
    }
    let node_count = reader.u16()? as usize;
    if node_count > BOX_LENS_MAX_NODES {
        return Err(ProtoError::Oversized(node_count));
    }
    let mut offsets = Vec::with_capacity(node_count);
    for _ in 0..node_count {
        let start = reader.pos;
        read_node(&mut reader)?;
        offsets.push((
            u32::try_from(start).map_err(|_| ProtoError::Oversized(start))?,
            u32::try_from(reader.pos - start).map_err(|_| ProtoError::Oversized(reader.pos - start))?,
        ));
    }
    Ok(offsets)
}

/// Decode exactly one node record (as returned by [`box_lens_node_offsets`]).
pub fn decode_box_lens_node(buf: &[u8]) -> Result<BoxLensNode, ProtoError> {
    read_node(&mut BoxLensReader::new(buf))
}

/// One accessibility event, kept in a bounded agent-side journal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoxLensEvent {
    pub seq: u64,
    /// Raw `AccessibilityEvent.getEventType()` value.
    pub event_type: u32,
    pub window_id: i32,
    pub package: String,
    pub class: String,
    pub text: String,
}

pub const BOX_LENS_MAX_EVENTS: usize = 128;

/// Encode a UI event journal (`u16 count` + records).
pub fn encode_box_lens_events(events: &[BoxLensEvent]) -> Result<Vec<u8>, ProtoError> {
    if events.len() > BOX_LENS_MAX_EVENTS {
        return Err(ProtoError::Oversized(events.len()));
    }
    let mut out = Vec::with_capacity(2 + events.len() * 48);
    out.extend_from_slice(&(events.len() as u16).to_be_bytes());
    for event in events {
        out.extend_from_slice(&event.seq.to_be_bytes());
        out.extend_from_slice(&event.event_type.to_be_bytes());
        out.extend_from_slice(&event.window_id.to_be_bytes());
        push_str(&mut out, &event.package)?;
        push_str(&mut out, &event.class)?;
        push_str(&mut out, &event.text)?;
    }
    Ok(out)
}

/// Decode a UI event journal.
pub fn decode_box_lens_events(buf: &[u8]) -> Result<Vec<BoxLensEvent>, ProtoError> {
    let mut reader = BoxLensReader::new(buf);
    let count = reader.u16()? as usize;
    if count > BOX_LENS_MAX_EVENTS {
        return Err(ProtoError::Oversized(count));
    }
    let mut events = Vec::with_capacity(count.min(reader.remaining() / 20));
    for _ in 0..count {
        events.push(BoxLensEvent {
            seq: reader.u64()?,
            event_type: reader.u32()?,
            window_id: reader.i32()?,
            package: reader.string()?,
            class: reader.string()?,
            text: reader.string()?,
        });
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(path: &str) -> BoxLensNode {
        BoxLensNode {
            id: format!("pkg:id/{path}"),
            text: format!("text {path}"),
            desc: format!("desc {path}"),
            hint: "hint".to_owned(),
            state_desc: "state".to_owned(),
            class: "android.widget.Button".to_owned(),
            package: "pkg".to_owned(),
            path: path.to_owned(),
            window_id: 101,
            parent: 0,
            depth: 2,
            actions: UI_ACTION_CLICK | UI_ACTION_SHOW_ON_SCREEN,
            bounds: [1, 2, 3, 4],
            clickable: true,
            enabled: true,
            visible: true,
            ..BoxLensNode::default()
        }
    }

    #[test]
    fn tc_info_01_roundtrip_keeps_every_field() {
        let snapshot = BoxLensSnapshot {
            active_package: Some("pkg".to_owned()),
            activity: Some("pkg/.Main".to_owned()),
            windows: vec![
                BoxLensWindow {
                    id: 101,
                    kind: UI_WINDOW_APPLICATION,
                    layer: 0,
                    active: true,
                    focused: true,
                    bounds: [0, 0, 1080, 2340],
                    title: "App".to_owned(),
                },
                BoxLensWindow {
                    id: 102,
                    kind: UI_WINDOW_INPUT_METHOD,
                    layer: 3,
                    active: false,
                    focused: false,
                    bounds: [0, 1500, 1080, 2340],
                    title: String::new(),
                },
            ],
            nodes: vec![node("0"), node("0/1")],
        };
        let encoded = encode_box_lens_snapshot(&snapshot).unwrap();
        assert_eq!(decode_box_lens_snapshot(&encoded).unwrap(), snapshot);
    }

    #[test]
    fn tc_info_02_v1_payload_upgrades_cleanly() {
        let v1 = [
            0, 1, // count
            1, // clickable
            0, 0, 0, 10, 0, 0, 0, 20, 0, 0, 0, 30, 0, 0, 0, 40, // bounds
            0, 2, b'i', b'd', 0, 0, // id
            0, 0, // text
            0, 1, b'd', // desc
        ];
        let snapshot = decode_box_lens_tree(&v1).unwrap();
        assert_eq!(snapshot.windows, Vec::new());
        assert_eq!(snapshot.nodes.len(), 1);
        let node = &snapshot.nodes[0];
        assert_eq!(node.id, "id");
        assert_eq!(node.path, "0");
        assert!(node.clickable && node.enabled && node.visible);
        assert_eq!(node.parent, u16::MAX);
        assert_eq!(node.bounds, [10, 20, 30, 40]);
    }

    #[test]
    fn tc_info_03_unknown_version_is_rejected() {
        let payload = [BOX_LENS_MARKER, 9];
        assert_eq!(
            decode_box_lens_tree(&payload),
            Err(ProtoError::UnsupportedUiVersion(9))
        );
    }

    #[test]
    fn tc_info_04_truncation_never_panics() {
        let snapshot = BoxLensSnapshot {
            active_package: Some("pkg".to_owned()),
            activity: Some("act".to_owned()),
            windows: vec![BoxLensWindow {
                id: 1,
                title: "w".to_owned(),
                ..BoxLensWindow::default()
            }],
            nodes: vec![node("0")],
        };
        let encoded = encode_box_lens_snapshot(&snapshot).unwrap();
        for cut in 0..encoded.len() {
            let result = decode_box_lens_snapshot(&encoded[..cut]);
            assert!(result.is_err(), "cut {cut} decoded: {result:?}");
        }
        assert_eq!(decode_box_lens_snapshot(&encoded).unwrap(), snapshot);
    }

    #[test]
    fn tc_info_05_invalid_utf8_is_rejected() {
        let mut payload = vec![BOX_LENS_MARKER, BOX_LENS_WIRE_VERSION, 0, 0, 0];
        payload.extend_from_slice(&1u16.to_be_bytes());
        payload.extend_from_slice(&[0u8; 30]);
        payload.extend_from_slice(&1u16.to_be_bytes());
        payload.push(0xFF);
        for _ in 0..7 {
            payload.extend_from_slice(&0u16.to_be_bytes());
        }
        assert_eq!(decode_box_lens_tree(&payload), Err(ProtoError::InvalidUtf8));
    }

    #[test]
    fn tc_info_06_long_strings_fail_instead_of_truncating() {
        let long = "a".repeat(u16::MAX as usize + 1);
        let err = encode_box_lens_tree(
            None,
            &[],
            &[BoxLensNode {
                text: long,
                ..BoxLensNode::default()
            }],
        );
        assert_eq!(err, Err(ProtoError::Oversized(u16::MAX as usize + 1)));
    }

    #[test]
    fn tc_info_07_multi_window_roundtrip() {
        let windows = vec![
            BoxLensWindow {
                id: 1,
                kind: UI_WINDOW_APPLICATION,
                active: true,
                focused: true,
                bounds: [0, 0, 10, 20],
                ..BoxLensWindow::default()
            },
            BoxLensWindow {
                id: 2,
                kind: UI_WINDOW_INPUT_METHOD,
                layer: 5,
                ..BoxLensWindow::default()
            },
            BoxLensWindow {
                id: 3,
                kind: UI_WINDOW_SYSTEM,
                title: "Navigation bar".to_owned(),
                ..BoxLensWindow::default()
            },
        ];
        let encoded = encode_box_lens_tree(None, &windows, &[]).unwrap();
        let decoded = decode_box_lens_tree(&encoded).unwrap();
        assert_eq!(decoded.windows, windows);
        assert_eq!(decoded.windows[0].kind_name(), "application");
        assert_eq!(decoded.windows[1].kind_name(), "input_method");
        assert_eq!(decoded.windows[2].kind_name(), "system");
    }

    #[test]
    fn tc_info_08_each_flag_roundtrips_alone() {
        let cases: [(u16, fn(&mut BoxLensNode)); 12] = [
            (UI_FLAG_CLICKABLE, |n| n.clickable = true),
            (UI_FLAG_LONG_CLICKABLE, |n| n.long_clickable = true),
            (UI_FLAG_ENABLED, |n| n.enabled = true),
            (UI_FLAG_FOCUSABLE, |n| n.focusable = true),
            (UI_FLAG_FOCUSED, |n| n.focused = true),
            (UI_FLAG_SELECTED, |n| n.selected = true),
            (UI_FLAG_CHECKABLE, |n| n.checkable = true),
            (UI_FLAG_CHECKED, |n| n.checked = true),
            (UI_FLAG_SCROLLABLE, |n| n.scrollable = true),
            (UI_FLAG_EDITABLE, |n| n.editable = true),
            (UI_FLAG_PASSWORD, |n| n.password = true),
            (UI_FLAG_VISIBLE, |n| n.visible = true),
        ];
        for (bit, set) in cases {
            let mut node = BoxLensNode::default();
            set(&mut node);
            assert_eq!(node.flags(), bit);
            let encoded = encode_box_lens_tree(None, &[], &[node]).unwrap();
            let decoded = decode_box_lens_tree(&encoded).unwrap();
            assert_eq!(decoded.nodes[0].flags(), bit);
        }
    }

    #[test]
    fn tc_info_09_action_bitmask_roundtrips() {
        let mask = UI_ACTION_NAMES.iter().fold(0, |mask, (bit, _)| mask | bit);
        let mut node = BoxLensNode::default();
        node.actions = mask;
        let encoded = encode_box_lens_tree(None, &[], &[node]).unwrap();
        let decoded = decode_box_lens_tree(&encoded).unwrap();
        assert_eq!(decoded.nodes[0].actions, mask);
        let names = ui_action_names(mask);
        assert_eq!(names.len(), UI_ACTION_NAMES.len());
        assert_eq!(names[0], "click");
        assert_eq!(names.last().unwrap(), &"cut");
        assert!(ui_action_names(1 << 31).is_empty());
    }

    #[test]
    fn tc_info_10_hierarchy_and_bounds_roundtrip() {
        let mut root = node("0");
        root.parent = BOX_LENS_PARENT_NONE;
        root.depth = 0;
        let mut child = node("0/0");
        child.parent = 0;
        child.depth = 1;
        child.bounds = [i32::MIN, -1, 0, i32::MAX];
        let encoded = encode_box_lens_tree(None, &[], &[root, child]).unwrap();
        let decoded = decode_box_lens_tree(&encoded).unwrap();
        assert_eq!(decoded.nodes[0].parent, BOX_LENS_PARENT_NONE);
        assert_eq!(decoded.nodes[1].parent, 0);
        assert_eq!(decoded.nodes[1].depth, 1);
        assert_eq!(decoded.nodes[1].bounds, [i32::MIN, -1, 0, i32::MAX]);
        assert_eq!(decoded.nodes[1].path, "0/0");
    }

    #[test]
    fn tc_info_11_bounds_keep_every_i32() {
        let extremes = [i32::MIN, -1, 0, 1, i32::MAX];
        let mut nodes: Vec<BoxLensNode> = extremes
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let mut node = node(&index.to_string());
                node.bounds = [*value; 4];
                node
            })
            .collect();
        let mut ordered = node("ordered");
        ordered.bounds = [i32::MAX, i32::MIN, 7, -7];
        nodes.push(ordered);

        let encoded = encode_box_lens_tree(None, &[], &nodes).unwrap();
        let decoded = decode_box_lens_tree(&encoded).unwrap();
        for (index, value) in extremes.iter().enumerate() {
            assert_eq!(decoded.nodes[index].bounds, [*value; 4]);
        }
        assert_eq!(
            decoded.nodes.last().unwrap().bounds,
            [i32::MAX, i32::MIN, 7, -7]
        );
    }

    #[test]
    fn tc_info_12_nodes_point_at_existing_windows() {
        let windows = vec![
            BoxLensWindow {
                id: 101,
                kind: UI_WINDOW_APPLICATION,
                ..BoxLensWindow::default()
            },
            BoxLensWindow {
                id: 102,
                kind: UI_WINDOW_INPUT_METHOD,
                ..BoxLensWindow::default()
            },
        ];
        let mut a = node("0");
        a.window_id = 101;
        let mut b = node("0/0");
        b.window_id = 102;
        let mut c = node("0/1");
        c.window_id = 101;
        let encoded = encode_box_lens_tree(None, &windows, &[a, b, c]).unwrap();
        let decoded = decode_box_lens_tree(&encoded).unwrap();

        let ids: Vec<i32> = decoded.windows.iter().map(|window| window.id).collect();
        assert_eq!(ids, [101, 102]);
        assert_eq!(
            decoded.nodes.iter().map(|node| node.window_id).collect::<Vec<_>>(),
            [101, 102, 101]
        );
        assert!(decoded.nodes.iter().all(|node| ids.contains(&node.window_id)));
    }

    #[test]
    fn tc_info_13_password_fields_are_redacted_for_display() {
        let node = BoxLensNode {
            text: "secret".to_owned(),
            hint: "PIN".to_owned(),
            password: true,
            ..BoxLensNode::default()
        };
        assert_eq!(node.display_text(), "<password>");
        assert_eq!(node.display_hint(), "");
        assert_eq!(node.to_v1().text, "<password>");
        assert!(node.password);
    }

    #[test]
    fn tc_info_14_caps_are_enforced_on_write_and_read() {
        let nodes: Vec<BoxLensNode> = (0..BOX_LENS_MAX_NODES + 100)
            .map(|_| BoxLensNode::default())
            .collect();
        let windows: Vec<BoxLensWindow> = (0..BOX_LENS_MAX_WINDOWS + 8)
            .map(|_| BoxLensWindow::default())
            .collect();
        let encoded = encode_box_lens_tree(None, &windows, &nodes).unwrap();
        let decoded = decode_box_lens_tree(&encoded).unwrap();
        assert_eq!(decoded.nodes.len(), BOX_LENS_MAX_NODES);
        assert_eq!(decoded.windows.len(), BOX_LENS_MAX_WINDOWS);
        assert!(decoded.truncated_nodes() && decoded.truncated_windows());

        let mut oversized = vec![BOX_LENS_MARKER, BOX_LENS_WIRE_VERSION, 0, 0, 0];
        oversized.extend_from_slice(&(BOX_LENS_MAX_NODES as u16 + 1).to_be_bytes());
        assert_eq!(
            decode_box_lens_tree(&oversized),
            Err(ProtoError::Oversized(BOX_LENS_MAX_NODES + 1))
        );
    }

    #[test]
    fn tc_info_15_empty_package_and_activity_are_none() {
        let snapshot = BoxLensSnapshot::default();
        let encoded = encode_box_lens_snapshot(&snapshot).unwrap();
        let decoded = decode_box_lens_snapshot(&encoded).unwrap();
        assert_eq!(decoded.active_package, None);
        assert_eq!(decoded.activity, None);
    }

    fn sample_delta() -> BoxLensDelta {
        BoxLensDelta {
            base_seq: 7,
            seq: 8,
            activity: Some(None),
            active_package: Some(Some("pkg".to_owned())),
            windows: Some(vec![BoxLensWindow {
                id: 1,
                kind: UI_WINDOW_APPLICATION,
                active: true,
                ..BoxLensWindow::default()
            }]),
            prefix: 1,
            suffix: 2,
            old_count: 5,
            new_count: 4,
            nodes: vec![node("x")],
        }
    }

    #[test]
    fn tc_info_20_ui_event_journal_roundtrips() {
        let events = vec![
            BoxLensEvent {
                seq: 1,
                event_type: 0x20,
                window_id: 10,
                package: "pkg".to_owned(),
                class: "android.widget.Button".to_owned(),
                text: "Send".to_owned(),
            },
            BoxLensEvent { seq: 2, event_type: 0x800, ..BoxLensEvent::default() },
        ];
        let encoded = encode_box_lens_events(&events).unwrap();
        assert_eq!(decode_box_lens_events(&encoded).unwrap(), events);
        for cut in 0..encoded.len() {
            assert!(decode_box_lens_events(&encoded[..cut]).is_err(), "cut {cut}");
        }
        let many: Vec<BoxLensEvent> = (0..BOX_LENS_MAX_EVENTS + 1).map(|_| BoxLensEvent::default()).collect();
        assert_eq!(encode_box_lens_events(&many), Err(ProtoError::Oversized(BOX_LENS_MAX_EVENTS + 1)));
    }

    #[test]
    fn tc_info_19_delta_between_reconstructs_the_current_snapshot() {
        let base = BoxLensSnapshot {
            active_package: Some("pkg".to_owned()),
            activity: Some("pkg/.A".to_owned()),
            windows: vec![BoxLensWindow { id: 1, ..BoxLensWindow::default() }],
            nodes: vec![node("a"), node("b"), node("c")],
        };
        let current = BoxLensSnapshot {
            active_package: Some("pkg".to_owned()),
            activity: Some("pkg/.B".to_owned()),
            windows: vec![BoxLensWindow { id: 2, ..BoxLensWindow::default() }],
            nodes: vec![node("a"), node("B"), node("c"), node("d")],
        };
        let delta = box_lens_delta_between(&base, &current, 4, 5);
        assert_eq!(delta.base_seq, 4);
        assert_eq!(delta.seq, 5);
        assert_eq!(delta.activity, Some(Some("pkg/.B".to_owned())));
        assert_eq!(delta.active_package, None, "unchanged metadata is omitted");
        assert_eq!(delta.windows, Some(current.windows.clone()));
        assert_eq!(delta.prefix, 1);
        assert_eq!(delta.suffix, 0, "the appended node breaks the suffix");
        let mut rebuilt = Vec::new();
        rebuilt.extend_from_slice(&base.nodes[..delta.prefix]);
        rebuilt.extend(delta.nodes.iter().cloned());
        rebuilt.extend_from_slice(&base.nodes[base.nodes.len() - delta.suffix..]);
        assert_eq!(rebuilt, current.nodes);
    }

    #[test]
    fn tc_info_16_delta_roundtrip_keeps_metadata_and_splice() {
        let delta = sample_delta();
        assert_eq!(decode_box_lens_delta(&encode_box_lens_delta(&delta).unwrap()).unwrap(), delta);
        let minimal = BoxLensDelta {
            activity: None,
            active_package: None,
            windows: None,
            ..sample_delta()
        };
        assert_eq!(
            decode_box_lens_delta(&encode_box_lens_delta(&minimal).unwrap()).unwrap(),
            minimal
        );
    }

    #[test]
    fn tc_info_17_delta_rejects_bad_version_and_truncation() {
        let encoded = encode_box_lens_delta(&sample_delta()).unwrap();
        for cut in 0..encoded.len() {
            assert!(decode_box_lens_delta(&encoded[..cut]).is_err(), "cut {cut}");
        }
        let mut bad = encoded;
        bad[0] = 9;
        assert_eq!(decode_box_lens_delta(&bad), Err(ProtoError::UnsupportedUiVersion(9)));
    }

    #[test]
    fn tc_info_18_delta_refuses_oversized_node_lists() {
        let delta = BoxLensDelta {
            nodes: (0..BOX_LENS_MAX_NODES + 1).map(|_| BoxLensNode::default()).collect(),
            ..sample_delta()
        };
        assert_eq!(
            encode_box_lens_delta(&delta),
            Err(ProtoError::Oversized(BOX_LENS_MAX_NODES + 1))
        );
    }
}
