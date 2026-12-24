//! Host-side UI mirror: seq-checked snapshots and deltas published through a
//! `0600` shared-memory file.
//!
//! The daemon keeps one [`UiMirror`] per device serial. Full snapshots come
//! from the agent (BoxLens protocol) and incremental updates are splice deltas with
//! an explicit `base_seq`. A delta whose base does not match the mirror is
//! rejected, never applied partially; a gap marks the mirror stale so the
//! caller resyncs with a full snapshot.
//!
//! Published snapshots use the same tmpfs-backed file layout as the frame
//! cache: a fixed header plus the BoxLens payload, written to a temp file and
//! atomically renamed. Readers therefore see either the previous or the new
//! snapshot, and the CRC rejects anything torn or truncated.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use box_proto::{
    BOX_LENS_MAX_NODES, BoxLensDelta, BoxLensNode, BoxLensSnapshot, decode_box_lens_node, decode_box_lens_snapshot,
    encode_box_lens_snapshot, box_lens_node_offsets,
};

pub const UI_SHM_MAGIC: &[u8; 8] = b"BXUI0002";
pub const UI_SHM_HEADER_LEN: usize = 32;

#[derive(Debug, PartialEq, Eq)]
pub enum MirrorError {
    /// The delta is older than the mirror; the mirror itself is still valid.
    Stale { mirror_seq: u64, base_seq: u64 },
    /// A delta was lost; the mirror is now stale and needs a full resync.
    Gap { mirror_seq: u64, base_seq: u64 },
    NoSnapshot,
    TooLarge(usize),
    InvalidDelta(&'static str),
}

impl std::fmt::Display for MirrorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stale { mirror_seq, base_seq } => write!(
                f,
                "stale UI delta: base_seq {base_seq} is older than mirror seq {mirror_seq}"
            ),
            Self::Gap { mirror_seq, base_seq } => write!(
                f,
                "UI delta gap: base_seq {base_seq} does not follow mirror seq {mirror_seq}; resync required"
            ),
            Self::NoSnapshot => write!(f, "UI mirror has no snapshot; full sync required"),
            Self::TooLarge(n) => write!(f, "UI snapshot too large: {n} nodes"),
            Self::InvalidDelta(reason) => write!(f, "invalid UI delta: {reason}"),
        }
    }
}

impl std::error::Error for MirrorError {}

/// Per-device mirror of the latest UI snapshot.
#[derive(Debug)]
pub struct UiMirror {
    serial: String,
    seq: u64,
    snapshot: Option<BoxLensSnapshot>,
    stale: bool,
    max_nodes: usize,
}

impl UiMirror {
    pub fn new(serial: impl Into<String>) -> Self {
        Self::with_limit(serial, BOX_LENS_MAX_NODES)
    }

    pub fn with_limit(serial: impl Into<String>, max_nodes: usize) -> Self {
        Self {
            serial: serial.into(),
            seq: 0,
            snapshot: None,
            stale: true,
            max_nodes,
        }
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// The current snapshot, or `None` while the mirror is stale.
    pub fn snapshot(&self) -> Option<&BoxLensSnapshot> {
        if self.stale { None } else { self.snapshot.as_ref() }
    }

    /// The last stored snapshot even when stale (diagnostics only).
    pub fn last_snapshot(&self) -> Option<&BoxLensSnapshot> {
        self.snapshot.as_ref()
    }

    pub fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Install a full snapshot at `seq` (initial sync or resync).
    pub fn install(&mut self, seq: u64, snapshot: BoxLensSnapshot) -> Result<u64, MirrorError> {
        if snapshot.nodes.len() > self.max_nodes {
            return Err(MirrorError::TooLarge(snapshot.nodes.len()));
        }
        if self.snapshot.is_some() && seq < self.seq {
            return Err(MirrorError::Stale {
                mirror_seq: self.seq,
                base_seq: seq,
            });
        }
        self.seq = seq;
        self.snapshot = Some(snapshot);
        self.stale = false;
        Ok(self.seq)
    }

    /// Apply a splice delta. Rejects without mutating on any validation error.
    pub fn apply(&mut self, delta: &BoxLensDelta) -> Result<u64, MirrorError> {
        let Some(snapshot) = self.snapshot.as_mut() else {
            self.stale = true;
            return Err(MirrorError::NoSnapshot);
        };
        if delta.base_seq != self.seq {
            if delta.base_seq < self.seq {
                return Err(MirrorError::Stale {
                    mirror_seq: self.seq,
                    base_seq: delta.base_seq,
                });
            }
            self.stale = true;
            return Err(MirrorError::Gap {
                mirror_seq: self.seq,
                base_seq: delta.base_seq,
            });
        }
        if delta.seq <= delta.base_seq {
            return Err(MirrorError::InvalidDelta("seq must increase"));
        }
        if delta.old_count != snapshot.nodes.len() {
            return Err(MirrorError::InvalidDelta("old_count does not match the mirror"));
        }
        if delta.prefix + delta.suffix > delta.old_count {
            return Err(MirrorError::InvalidDelta("prefix + suffix exceeds old_count"));
        }
        if delta.prefix + delta.nodes.len() + delta.suffix != delta.new_count {
            return Err(MirrorError::InvalidDelta("new_count does not match the splice"));
        }
        if delta.new_count > self.max_nodes {
            return Err(MirrorError::TooLarge(delta.new_count));
        }
        let mut nodes = Vec::with_capacity(delta.new_count);
        nodes.extend_from_slice(&snapshot.nodes[..delta.prefix]);
        nodes.extend(delta.nodes.iter().cloned());
        nodes.extend_from_slice(&snapshot.nodes[delta.old_count - delta.suffix..]);
        snapshot.nodes = nodes;
        if let Some(windows) = &delta.windows {
            snapshot.windows = windows.clone();
        }
        if let Some(activity) = &delta.activity {
            snapshot.activity = activity.clone();
        }
        if let Some(package) = &delta.active_package {
            snapshot.active_package = package.clone();
        }
        self.seq = delta.seq;
        self.stale = false;
        Ok(self.seq)
    }

    /// Shared-memory file for this device's published snapshot.
    pub fn shm_path(&self) -> PathBuf {
        shm_ui_path(&self.serial)
    }

    /// Publish the current snapshot (password fields redacted) to the shm file.
    pub fn publish(&self) -> io::Result<Option<PathBuf>> {
        let path = self.shm_path();
        Ok(self.publish_to(&path)?.then_some(path))
    }

    /// Publish to an explicit path; returns whether a snapshot was written.
    pub fn publish_to(&self, path: &Path) -> io::Result<bool> {
        let Some(snapshot) = &self.snapshot else {
            return Ok(false);
        };
        let mut redacted = snapshot.clone();
        redacted.redact_passwords();
        let payload = encode_box_lens_snapshot(&redacted)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        publish_bytes(path, self.seq, &payload)?;
        Ok(true)
    }
}

/// Read a published snapshot; `None` when missing, torn or invalid.
pub fn read_published(path: &Path) -> Option<(u64, BoxLensSnapshot)> {
    let buf = fs::read(path).ok()?;
    let header = buf.get(..UI_SHM_HEADER_LEN)?;
    if &header[..8] != UI_SHM_MAGIC {
        return None;
    }
    let seq = u64::from_le_bytes(header[8..16].try_into().ok()?);
    let len = u32::from_le_bytes(header[24..28].try_into().ok()?) as usize;
    let crc = u32::from_le_bytes(header[28..32].try_into().ok()?);
    let count = u32::from_be_bytes(buf.get(32..36)?.try_into().ok()?) as usize;
    let payload_start = UI_SHM_HEADER_LEN + 4 + count.checked_mul(8)?;
    let payload = buf.get(payload_start..)?;
    if payload.len() != len || crc32(payload) != crc {
        return None;
    }
    let snapshot = decode_box_lens_snapshot(payload).ok()?;
    Some((seq, snapshot))
}

/// Indexed read of a single node: header + one index entry + one node record.
///
/// The file is replaced by atomic rename, so a reader always sees one
/// consistent publish and does not need to decode the rest of the payload.
pub fn read_published_node(path: &Path, index: usize) -> Option<BoxLensNode> {
    PublishedReader::open(path)?.node(index)
}

/// Indexed reader that keeps the file open: per-node reads skip both the
/// full-payload decode and the file open, so repeated reads stay in the µs.
pub struct PublishedReader {
    file: fs::File,
    index: Vec<(u32, u32)>,
    payload_start: usize,
    payload_len: usize,
}

impl PublishedReader {
    pub fn open(path: &Path) -> Option<Self> {
        let file = fs::File::open(path).ok()?;
        let mut header = [0u8; UI_SHM_HEADER_LEN];
        read_exact_at(&file, &mut header, 0).ok()?;
        if &header[..8] != UI_SHM_MAGIC {
            return None;
        }
        let payload_len = u32::from_le_bytes(header[24..28].try_into().ok()?) as usize;
        let mut count = [0u8; 4];
        read_exact_at(&file, &mut count, UI_SHM_HEADER_LEN as u64).ok()?;
        let count = u32::from_be_bytes(count) as usize;
        let mut raw = vec![0u8; count * 8];
        read_exact_at(&file, &mut raw, (UI_SHM_HEADER_LEN + 4) as u64).ok()?;
        let index = raw
            .chunks_exact(8)
            .map(|entry| {
                (
                    u32::from_be_bytes(entry[0..4].try_into().unwrap()),
                    u32::from_be_bytes(entry[4..8].try_into().unwrap()),
                )
            })
            .collect();
        Some(Self {
            file,
            index,
            payload_start: UI_SHM_HEADER_LEN + 4 + count * 8,
            payload_len,
        })
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Decode only the node at `index` with a single positional read.
    pub fn node(&mut self, index: usize) -> Option<BoxLensNode> {
        let (offset, node_len) = *self.index.get(index)?;
        let offset = offset as usize;
        let node_len = node_len as usize;
        if offset.checked_add(node_len)? > self.payload_len {
            return None;
        }
        let mut node = vec![0u8; node_len];
        read_exact_at(&self.file, &mut node, (self.payload_start + offset) as u64).ok()?;
        decode_box_lens_node(&node).ok()
    }
}

#[cfg(unix)]
fn read_exact_at(file: &fs::File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        match file.read_at(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(ref error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn read_exact_at(file: &fs::File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(ref error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn publish_bytes(path: &Path, seq: u64, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidInput, "UI snapshot payload too large")
    })?;
    let offsets = box_lens_node_offsets(payload).unwrap_or_default();
    let mut buf =
        Vec::with_capacity(UI_SHM_HEADER_LEN + 4 + offsets.len() * 8 + payload.len());
    buf.extend_from_slice(UI_SHM_MAGIC);
    buf.extend_from_slice(&seq.to_le_bytes());
    buf.extend_from_slice(&now_epoch_ms().to_le_bytes());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&crc32(payload).to_le_bytes());
    buf.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for (offset, length) in offsets {
        buf.extend_from_slice(&offset.to_be_bytes());
        buf.extend_from_slice(&length.to_be_bytes());
    }
    buf.extend_from_slice(payload);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, &buf)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, path)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn sanitize_serial(serial: &str) -> String {
    serial
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Shared-memory file used for a device's published UI snapshot.
pub fn shm_ui_path(serial: &str) -> PathBuf {
    let base = {
        #[cfg(target_os = "linux")]
        {
            let dev_shm = Path::new("/dev/shm");
            if dev_shm.is_dir() {
                dev_shm.to_path_buf()
            } else {
                env::temp_dir()
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            env::temp_dir()
        }
    };
    base.join(format!("box-adb-ui-{}.bin", sanitize_serial(serial)))
}

/// CRC-32 (IEEE) used to reject torn or truncated payloads.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = env::temp_dir().join(format!(
                "box-ui-mirror-{label}-{}-{stamp:x}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn node(text: &str) -> BoxLensNode {
        BoxLensNode {
            text: text.to_owned(),
            enabled: true,
            visible: true,
            ..BoxLensNode::default()
        }
    }

    fn nodes(texts: &[&str]) -> Vec<BoxLensNode> {
        texts.iter().map(|text| node(text)).collect()
    }

    fn texts(snapshot: &BoxLensSnapshot) -> Vec<String> {
        snapshot.nodes.iter().map(|n| n.text.clone()).collect()
    }

    fn snapshot(texts: &[&str]) -> BoxLensSnapshot {
        BoxLensSnapshot {
            nodes: nodes(texts),
            ..BoxLensSnapshot::default()
        }
    }

    fn delta(base_seq: u64, seq: u64, old: &[&str], new: &[&str]) -> BoxLensDelta {
        let old_nodes = nodes(old);
        let new_nodes = nodes(new);
        let shortest = old_nodes.len().min(new_nodes.len());
        let mut prefix = 0;
        while prefix < shortest && old_nodes[prefix] == new_nodes[prefix] {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix < shortest - prefix
            && old_nodes[old_nodes.len() - 1 - suffix] == new_nodes[new_nodes.len() - 1 - suffix]
        {
            suffix += 1;
        }
        BoxLensDelta {
            base_seq,
            seq,
            activity: None,
            active_package: None,
            windows: None,
            prefix,
            suffix,
            old_count: old_nodes.len(),
            new_count: new_nodes.len(),
            nodes: new_nodes[prefix..new_nodes.len() - suffix].to_vec(),
        }
    }

    #[test]
    fn tc_mirror_01_delta_sequence_equals_full_snapshot() {
        let mut mirror = UiMirror::new("SER");
        mirror.install(10, snapshot(&["a", "b", "c", "d"])).unwrap();
        mirror
            .apply(&delta(10, 11, &["a", "b", "c", "d"], &["a", "B", "c", "d"]))
            .unwrap();
        mirror
            .apply(&delta(11, 12, &["a", "B", "c", "d"], &["a", "B", "c", "e", "f"]))
            .unwrap();
        assert_eq!(mirror.seq(), 12);
        assert_eq!(
            texts(mirror.snapshot().unwrap()),
            ["a", "B", "c", "e", "f"]
        );
        assert_eq!(mirror.snapshot().unwrap(), &snapshot(&["a", "B", "c", "e", "f"]));
    }

    #[test]
    fn tc_mirror_02_stale_base_is_rejected_without_mutation() {
        let mut mirror = UiMirror::new("SER");
        mirror.install(5, snapshot(&["a"])).unwrap();
        let err = mirror.apply(&delta(4, 6, &["a"], &["b"])).unwrap_err();
        assert!(matches!(err, MirrorError::Stale { mirror_seq: 5, base_seq: 4 }));
        assert!(!mirror.is_stale());
        assert_eq!(mirror.seq(), 5);
        assert_eq!(texts(mirror.snapshot().unwrap()), ["a"]);
    }

    #[test]
    fn tc_mirror_03_gap_marks_the_mirror_stale() {
        let mut mirror = UiMirror::new("SER");
        mirror.install(5, snapshot(&["a"])).unwrap();
        let err = mirror.apply(&delta(6, 7, &["a"], &["b"])).unwrap_err();
        assert!(matches!(err, MirrorError::Gap { mirror_seq: 5, base_seq: 6 }));
        assert!(mirror.is_stale());
        assert!(mirror.snapshot().is_none());
        // A full resync recovers.
        mirror.install(7, snapshot(&["b"])).unwrap();
        assert_eq!(mirror.seq(), 7);
        assert!(!mirror.is_stale());
    }

    #[test]
    fn tc_mirror_04_concurrent_readers_never_see_torn_snapshots() {
        let dir = TestDir::new("concurrent");
        let path = dir.0.join("ui.bin");
        let stop = Arc::new(AtomicBool::new(false));
        let mut readers = Vec::new();
        for _ in 0..3 {
            let path = path.clone();
            let stop = Arc::clone(&stop);
            readers.push(thread::spawn(move || {
                let mut last_seen = 0u64;
                while !stop.load(Ordering::Acquire) {
                    if let Some((seq, snapshot)) = read_published(&path) {
                        assert!(!snapshot.nodes.is_empty());
                        assert!(seq >= last_seen, "seq went backwards: {last_seen} -> {seq}");
                        last_seen = seq;
                    }
                }
            }));
        }
        let mut mirror = UiMirror::new("SER");
        for seq in 1..=200u64 {
            let label = format!("n{seq}");
            mirror.install(seq, snapshot(&[label.as_str()])).unwrap();
            mirror.publish_to(&path).unwrap();
        }
        stop.store(true, Ordering::Release);
        for reader in readers {
            reader.join().unwrap();
        }
        let (seq, snapshot) = read_published(&path).unwrap();
        assert_eq!(seq, 200);
        assert_eq!(texts(&snapshot), ["n200"]);
    }

    #[test]
    #[cfg(unix)]
    fn tc_mirror_05_published_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("perms");
        let path = dir.0.join("ui.bin");
        publish_bytes(&path, 1, b"payload").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn tc_mirror_06_node_cap_is_enforced() {
        let mut mirror = UiMirror::with_limit("SER", 2);
        let err = mirror.install(1, snapshot(&["a", "b", "c"])).unwrap_err();
        assert_eq!(err, MirrorError::TooLarge(3));
        assert!(mirror.snapshot().is_none());
        mirror.install(1, snapshot(&["a", "b"])).unwrap();
        let err = mirror.apply(&delta(1, 2, &["a", "b"], &["a", "b", "c"])).unwrap_err();
        assert_eq!(err, MirrorError::TooLarge(3));
        assert_eq!(mirror.seq(), 1);
    }

    #[test]
    fn tc_mirror_07_password_text_never_reaches_the_shm_file() {
        let dir = TestDir::new("redact");
        let path = dir.0.join("ui.bin");
        let mut snapshot = snapshot(&["visible"]);
        snapshot.nodes.push(BoxLensNode {
            text: "secret123".to_owned(),
            hint: "PIN".to_owned(),
            password: true,
            ..BoxLensNode::default()
        });
        let mut mirror = UiMirror::new("SER");
        mirror.install(1, snapshot).unwrap();
        assert!(mirror.publish_to(&path).unwrap());
        let raw = fs::read(&path).unwrap();
        let as_text = String::from_utf8_lossy(&raw);
        assert!(!as_text.contains("secret123"), "password leaked into shm");
        assert!(as_text.contains("<password>"));
        let (_, decoded) = read_published(&path).unwrap();
        assert_eq!(decoded.nodes[1].text, "<password>");
        assert_eq!(decoded.nodes[1].hint, "");
        // The in-memory mirror keeps the raw value; only published copies redact.
        assert_eq!(mirror.snapshot().unwrap().nodes[1].text, "secret123");
    }

    #[test]
    fn tc_mirror_08_agent_loss_marks_the_mirror_stale() {
        let mut mirror = UiMirror::new("SER");
        mirror.install(1, snapshot(&["a"])).unwrap();
        mirror.mark_stale();
        assert!(mirror.is_stale());
        assert!(mirror.snapshot().is_none());
        assert_eq!(texts(mirror.last_snapshot().unwrap()), ["a"]);
    }

    #[test]
    fn tc_mirror_09_devices_use_separate_paths_and_snapshots() {
        let one = UiMirror::new("SER-1");
        let two = UiMirror::new("SER-2");
        assert_ne!(one.shm_path(), two.shm_path());
        assert!(one.shm_path().to_string_lossy().contains("SER-1"));
        assert!(two.shm_path().to_string_lossy().contains("SER-2"));
        let weird = UiMirror::new("host:port/with spaces");
        let name = weird
            .shm_path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(!name.contains('/') && !name.contains(' '), "{name}");
    }

    #[test]
    fn tc_mirror_10_published_read_benchmark() {
        let dir = TestDir::new("bench");
        let path = dir.0.join("ui.bin");
        let texts: Vec<String> = (0..BOX_LENS_MAX_NODES).map(|i| format!("node {i}")).collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let mut mirror = UiMirror::new("SER");
        mirror.install(1, snapshot(&refs)).unwrap();
        mirror.publish_to(&path).unwrap();

        let runs = 20;
        let start = std::time::Instant::now();
        for _ in 0..runs {
            let (seq, snapshot) = read_published(&path).unwrap();
            assert_eq!(seq, 1);
            assert_eq!(snapshot.nodes.len(), BOX_LENS_MAX_NODES);
        }
        let published = start.elapsed() / runs;

        let start = std::time::Instant::now();
        for _ in 0..1000 {
            let current = mirror.snapshot().unwrap();
            assert!(current.nodes.iter().any(|n| n.text == "node 399"));
        }
        let in_process = start.elapsed() / 1000;
        let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
        eprintln!(
            "TC-MIRROR-10: in-process find over {} nodes {in_process:?}; published read {published:?} ({profile} build)",
            BOX_LENS_MAX_NODES
        );
        assert!(in_process < std::time::Duration::from_micros(200), "{in_process:?}");
        let published_bound = if cfg!(debug_assertions) {
            std::time::Duration::from_millis(100)
        } else {
            std::time::Duration::from_millis(10)
        };
        assert!(published < published_bound, "{published:?}");
    }

    #[test]
    fn tc_mirror_11_indexed_node_read_is_fast() {
        let dir = TestDir::new("indexed");
        let path = dir.0.join("ui.bin");
        let texts: Vec<String> = (0..BOX_LENS_MAX_NODES).map(|i| format!("node {i}")).collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let mut mirror = UiMirror::new("SER");
        mirror.install(1, snapshot(&refs)).unwrap();
        mirror.publish_to(&path).unwrap();

        let last = read_published_node(&path, BOX_LENS_MAX_NODES - 1).unwrap();
        assert_eq!(last.text, "node 399");
        assert!(read_published_node(&path, BOX_LENS_MAX_NODES).is_none());
        assert!(read_published_node(&path, 0).is_some());

        let runs = 200;
        let start = std::time::Instant::now();
        for _ in 0..runs {
            assert_eq!(read_published_node(&path, 399).unwrap().text, "node 399");
        }
        let cold = start.elapsed() / runs;

        let mut reader = PublishedReader::open(&path).unwrap();
        assert_eq!(reader.len(), BOX_LENS_MAX_NODES);
        let start = std::time::Instant::now();
        for _ in 0..runs {
            assert_eq!(reader.node(399).unwrap().text, "node 399");
        }
        let warm = start.elapsed() / runs;
        let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
        eprintln!(
            "TC-MIRROR-11: indexed node read warm {warm:?} (cold open {cold:?}, {profile})"
        );
        let bound = if cfg!(debug_assertions) {
            std::time::Duration::from_millis(1)
        } else {
            std::time::Duration::from_micros(50)
        };
        assert!(warm < bound, "indexed read {warm:?} exceeds {bound:?}");
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
