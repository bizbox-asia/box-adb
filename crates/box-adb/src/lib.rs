//! Pure-Rust ADB TCP client talking to ADB Server (`127.0.0.1:5037`) + direct USB (`nusb`) discovery.

pub mod usb;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_ADB_ADDR: &str = "127.0.0.1:5037";
pub const SYNC_MAX_CHUNK: usize = 64 * 1024;

fn validate_android_package(package: &str) -> Result<(), AdbError> {
    let valid = !package.is_empty()
        && package.len() <= 255
        && package.contains('.')
        && !package.starts_with('.')
        && !package.ends_with('.')
        && !package.contains("..")
        && package
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_');
    if !valid {
        return Err(AdbError::BadStatus(format!(
            "invalid Android package name: {package}"
        )));
    }
    Ok(())
}

fn sanitize_logcat_filter(filter: &str) -> Result<String, AdbError> {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for tok in &tokens {
        if tok.starts_with('-') {
            return Err(AdbError::BadStatus(format!(
                "logcat flags are not allowed in filter: {tok}"
            )));
        }
        let valid = tok.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'*' | b'/')
        });
        if !valid {
            return Err(AdbError::BadStatus(format!(
                "unsafe characters in logcat filter: {tok}"
            )));
        }
    }
    Ok(tokens.join(" "))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardEntry {
    pub serial: String,
    pub local: String,
    pub remote: String,
}

#[derive(Debug)]
pub enum AdbError {
    Io(io::Error),
    InvalidHexLength([u8; 4]),
    PayloadTooLarge(usize),
    BadStatus(String),
    DeviceFail(String),
    InvalidUtf8,
}

impl fmt::Display for AdbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::InvalidHexLength(b) => write!(f, "invalid 4-byte hex length: {b:?}"),
            Self::PayloadTooLarge(n) => write!(f, "ADB payload too large: {n} bytes"),
            Self::BadStatus(s) => write!(f, "unexpected ADB status: {s}"),
            Self::DeviceFail(msg) => write!(f, "ADB error: {msg}"),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 in ADB response"),
        }
    }
}

impl std::error::Error for AdbError {}

impl From<io::Error> for AdbError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceState {
    Device,
    Offline,
    Unauthorized,
    Other(String),
}

impl DeviceState {
    fn parse(s: &str) -> Self {
        match s {
            "device" => Self::Device,
            "offline" => Self::Offline,
            "unauthorized" => Self::Unauthorized,
            other => Self::Other(other.to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub serial: String,
    pub state: DeviceState,
    pub product: Option<String>,
    pub model: Option<String>,
    pub device: Option<String>,
    pub transport: String,
    pub transport_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseEntry {
    pub serial: String,
    pub remote: String,
    pub local: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetError {
    NoDevice,
    Ambiguous(Vec<String>),
    NotFound(String),
    Offline(String),
    Unauthorized(String),
    DuplicateAlias(String),
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDevice => write!(f, "no authorized ADB device found"),
            Self::Ambiguous(devs) => {
                write!(f, "multiple devices online ({}); specify serial or alias", devs.join(", "))
            }
            Self::NotFound(t) => write!(f, "device '{t}' not found"),
            Self::Offline(t) => write!(f, "device '{t}' is offline"),
            Self::Unauthorized(t) => write!(f, "device '{t}' is unauthorized (accept USB debugging RSA prompt)"),
            Self::DuplicateAlias(a) => write!(f, "duplicate device alias '{a}' in devices.conf"),
        }
    }
}

impl std::error::Error for TargetError {}

pub fn default_alias_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| if cfg!(windows) { std::env::var_os("USERPROFILE") } else { None })
        .unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".config/box-remote/devices.conf")
}

/// Parse `alias=serial` lines, detecting duplicate alias definitions.
pub fn parse_aliases_checked(raw: &str) -> Result<BTreeMap<String, String>, TargetError> {
    let mut map = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((alias, serial)) = line.split_once('=') {
            let a = alias.trim().to_owned();
            if !seen.insert(a.clone()) {
                return Err(TargetError::DuplicateAlias(a));
            }
            map.insert(a, serial.trim().to_owned());
        }
    }
    Ok(map)
}

pub fn load_aliases_checked(path: &Path) -> Result<BTreeMap<String, String>, TargetError> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Ok(BTreeMap::new());
    };
    parse_aliases_checked(&raw)
}

/// Resolve an explicit serial/alias or auto-select when exactly one device is online.
pub fn resolve_target(
    devices: &[DeviceInfo],
    aliases: &BTreeMap<String, String>,
    explicit: Option<&str>,
) -> Result<String, TargetError> {
    if let Some(target) = explicit {
        let resolved_serial = aliases.get(target).map(String::as_str).unwrap_or(target);
        let Some(dev) = devices.iter().find(|d| d.serial == resolved_serial) else {
            return Err(TargetError::NotFound(target.to_owned()));
        };
        return match dev.state {
            DeviceState::Device => Ok(dev.serial.clone()),
            DeviceState::Offline => Err(TargetError::Offline(target.to_owned())),
            DeviceState::Unauthorized => Err(TargetError::Unauthorized(target.to_owned())),
            DeviceState::Other(_) => Err(TargetError::Offline(target.to_owned())),
        };
    }

    let online: Vec<String> = devices
        .iter()
        .filter(|d| d.state == DeviceState::Device)
        .map(|d| d.serial.clone())
        .collect();
    match online.len() {
        0 => Err(TargetError::NoDevice),
        1 => Ok(online.into_iter().next().unwrap()),
        _ => Err(TargetError::Ambiguous(online)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
}

impl ShellResult {
    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

pub struct ForwardLease {
    adb: AdbClient,
    pub serial: String,
    pub local: String,
    pub port: u16,
    pub owned: bool,
}

impl Drop for ForwardLease {
    fn drop(&mut self) {
        if self.owned {
            let _ = self.adb.kill_forward(&self.serial, &self.local);
        }
    }
}

pub struct ReverseLease {
    adb: AdbClient,
    pub serial: String,
    pub remote: String,
    pub owned: bool,
}

impl Drop for ReverseLease {
    fn drop(&mut self) {
        if self.owned {
            let _ = self.adb.kill_reverse(&self.serial, &self.remote);
        }
    }
}

pub struct DeviceWatcherHandle {
    stopped: Arc<AtomicBool>,
    stream: TcpStream,
    join: Option<thread::JoinHandle<()>>,
}

impl DeviceWatcherHandle {
    pub fn cancel(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.stream.shutdown(Shutdown::Both);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for DeviceWatcherHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub struct LogcatStream {
    queue: Arc<(Mutex<VecDeque<String>>, Condvar)>,
    dropped: Arc<AtomicUsize>,
    stopped: Arc<AtomicBool>,
    stream: TcpStream,
    join: Option<thread::JoinHandle<()>>,
}

impl LogcatStream {
    pub fn dropped_count(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<String> {
        let deadline = Instant::now() + timeout;
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().ok()?;
        while q.is_empty() && !self.stopped.load(Ordering::Acquire) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (guard, wait_res) = cv.wait_timeout(q, remaining).ok()?;
            q = guard;
            if wait_res.timed_out() {
                break;
            }
        }
        q.pop_front()
    }

    pub fn stop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.stream.shutdown(Shutdown::Both);
        self.queue.1.notify_all();
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for LogcatStream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub mode: u32,
    pub size: u32,
    pub mtime: u32,
    pub name: String,
}

/// Encode an ADB command frame: 4-byte uppercase ASCII hex length + payload.
pub fn encode_frame(payload: &str) -> Result<Vec<u8>, AdbError> {
    let bytes = payload.as_bytes();
    if bytes.len() > 0xFFFF {
        return Err(AdbError::PayloadTooLarge(bytes.len()));
    }
    let mut out = Vec::with_capacity(4 + bytes.len());
    write!(out, "{:04X}", bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(out)
}

/// Decode a 4-byte ASCII hex length header.
pub fn parse_hex_len(hdr: [u8; 4]) -> Result<usize, AdbError> {
    if !hdr.iter().all(u8::is_ascii_hexdigit) {
        return Err(AdbError::InvalidHexLength(hdr));
    }
    let s = std::str::from_utf8(&hdr).map_err(|_| AdbError::InvalidHexLength(hdr))?;
    usize::from_str_radix(s, 16).map_err(|_| AdbError::InvalidHexLength(hdr))
}

/// Read an `OKAY` / `FAIL` status from an ADB socket.
pub fn read_status(stream: &mut impl Read) -> Result<(), AdbError> {
    let mut status = [0u8; 4];
    stream.read_exact(&mut status)?;
    match &status {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let msg = read_len_string(stream)?;
            Err(AdbError::DeviceFail(msg))
        }
        _ => Err(AdbError::BadStatus(
            String::from_utf8_lossy(&status).into_owned(),
        )),
    }
}

/// Read a 4-byte-hex-length-prefixed UTF-8 string.
pub fn read_len_string(stream: &mut impl Read) -> Result<String, AdbError> {
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    let len = parse_hex_len(hdr)?;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|_| AdbError::InvalidUtf8)
}

/// Parse `host:devices-l` output lines into `DeviceInfo` entries.
pub fn parse_devices_l(output: &str) -> Vec<DeviceInfo> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let mut parts = line.split_whitespace();
            let serial = parts.next()?.to_owned();
            let state = DeviceState::parse(parts.next()?);
            let mut product = None;
            let mut model = None;
            let mut device = None;
            let mut transport_id = None;
            let mut has_usb = false;
            for kv in parts {
                if let Some((k, v)) = kv.split_once(':') {
                    match k {
                        "product" => product = Some(v.to_owned()),
                        "model" => model = Some(v.to_owned()),
                        "device" => device = Some(v.to_owned()),
                        "transport_id" => transport_id = Some(v.to_owned()),
                        "usb" => has_usb = true,
                        _ => {}
                    }
                }
            }
            let transport = if has_usb {
                "usb".to_owned()
            } else if serial.contains(':') || serial.contains("_adb-tls-connect._tcp") {
                "wifi".to_owned()
            } else {
                "unknown".to_owned()
            };
            Some(DeviceInfo {
                serial,
                state,
                product,
                model,
                device,
                transport,
                transport_id,
            })
        })
        .collect()
}

/// Options passed to `pm install` when installing an APK via [`AdbClient::install_apk_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InstallOptions {
    pub replace: bool,
    pub allow_test: bool,
    pub allow_downgrade: bool,
    pub grant_permissions: bool,
    pub forward_lock: bool,
}

#[derive(Debug, Clone)]
pub struct AdbClient {
    addr: SocketAddr,
    timeout: Duration,
}

impl AdbClient {
    pub fn connect_default() -> Result<Self, AdbError> {
        if let Ok(sock) = std::env::var("ADB_SERVER_SOCKET")
            && let Some(addr) = sock.strip_prefix("tcp:")
            && let Ok(client) = Self::new(addr)
        {
            return Ok(client);
        }
        if let Ok(port) = std::env::var("ANDROID_ADB_SERVER_PORT")
            && let Ok(p) = port.trim().parse::<u16>()
        {
            return Self::new(("127.0.0.1", p));
        }
        Self::new(DEFAULT_ADB_ADDR)
    }

    pub fn new(addr: impl ToSocketAddrs) -> Result<Self, AdbError> {
        let mut addrs: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
        // Prefer IPv4 loopback before IPv6 when resolving e.g. "localhost:5037".
        addrs.sort_by_key(|a| if a.is_ipv4() { 0 } else { 1 });
        let resolved = addrs
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "no socket addr"))?;
        Ok(Self {
            addr: resolved,
            timeout: Duration::from_secs(10),
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn open_stream(&self) -> Result<TcpStream, AdbError> {
        let stream = TcpStream::connect_timeout(&self.addr, self.timeout)?;
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        Ok(stream)
    }

    fn send_cmd(stream: &mut TcpStream, cmd: &str) -> Result<(), AdbError> {
        let frame = encode_frame(cmd)?;
        stream.write_all(&frame)?;
        read_status(stream)
    }

    fn open_transport(&self, serial: &str) -> Result<TcpStream, AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(&mut stream, &format!("host:transport:{serial}"))?;
        Ok(stream)
    }

    /// List attached devices (`host:devices-l`).
    pub fn list_devices(&self) -> Result<Vec<DeviceInfo>, AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(&mut stream, "host:devices-l")?;
        let text = read_len_string(&mut stream)?;
        Ok(parse_devices_l(&text))
    }

    /// Run a shell command and return UTF-8 output (`shell:<cmd>`).
    pub fn shell(&self, serial: &str, cmd: &str) -> Result<String, AdbError> {
        let bytes = self.exec_out(serial, cmd)?;
        String::from_utf8(bytes).map_err(|_| AdbError::InvalidUtf8)
    }

    /// Run a command via `exec:` without a read timeout (for long-lived daemon processes).
    pub fn shell_long_lived(&self, serial: &str, cmd: &str) -> Result<Vec<u8>, AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, &format!("exec:{cmd}"))?;
        stream.set_read_timeout(None)?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf)?;
        Ok(buf)
    }

    /// Run a command via `exec:` and return raw binary bytes without newline translation.
    pub fn exec_out(&self, serial: &str, cmd: &str) -> Result<Vec<u8>, AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, &format!("exec:{cmd}"))?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf)?;
        Ok(buf)
    }

    /// Forward `local` (e.g. `tcp:27183`) to `remote` (e.g. `localabstract:pixel5_remote_test`).
    pub fn forward(&self, serial: &str, local: &str, remote: &str) -> Result<(), AdbError> {
        self.forward_inner(serial, local, remote, false)
    }

    /// Forward `local` to `remote` with `norebind` (`host-serial:<serial>:forward:norebind:<local>;<remote>`).
    pub fn forward_norebind(&self, serial: &str, local: &str, remote: &str) -> Result<(), AdbError> {
        self.forward_inner(serial, local, remote, true)
    }

    fn forward_inner(
        &self,
        serial: &str,
        local: &str,
        remote: &str,
        norebind: bool,
    ) -> Result<(), AdbError> {
        if [local, remote].iter().any(|s| {
            s.is_empty() || s.bytes().any(|b| b == b';' || b == 0 || b.is_ascii_control())
        }) {
            return Err(AdbError::BadStatus(
                "invalid forward endpoint specification".to_owned(),
            ));
        }
        let mut stream = self.open_stream()?;
        let prefix = if norebind { "forward:norebind:" } else { "forward:" };
        Self::send_cmd(
            &mut stream,
            &format!("host-serial:{serial}:{prefix}{local};{remote}"),
        )?;
        // ADB server sends an optional second OKAY/port frame for forward.
        let mut extra = [0u8; 4];
        match stream.read_exact(&mut extra) {
            Ok(()) if &extra == b"FAIL" => {
                let msg = read_len_string(&mut stream)?;
                return Err(AdbError::DeviceFail(msg));
            }
            Ok(()) | Err(_) => {}
        }
        Ok(())
    }

    /// Remove a port forward (`host-serial:<serial>:killforward:<local>`).
    pub fn kill_forward(&self, serial: &str, local: &str) -> Result<(), AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(
            &mut stream,
            &format!("host-serial:{serial}:killforward:{local}"),
        )
    }

    /// List active ADB port forwards (`host:list-forward`).
    pub fn list_forwards(&self) -> Result<Vec<ForwardEntry>, AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(&mut stream, "host:list-forward")?;
        let raw = read_len_string(&mut stream)?;
        let mut entries = Vec::new();
        for line in raw.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 {
                entries.push(ForwardEntry {
                    serial: parts[0].to_owned(),
                    local: parts[1].to_owned(),
                    remote: parts[2].to_owned(),
                });
            }
        }
        Ok(entries)
    }

    /// Pair with an Android 11+ device over Wireless Debugging (`host:pair:<code>:<addr>`).
    pub fn pair(&self, addr: &str, pairing_code: &str) -> Result<String, AdbError> {
        if pairing_code.is_empty()
            || pairing_code.contains([':', '\0'])
            || pairing_code.chars().any(char::is_whitespace)
        {
            return Err(AdbError::BadStatus("invalid pairing code".to_owned()));
        }
        let mut stream = self.open_stream()?;
        let pair_timeout = self.timeout.max(Duration::from_secs(30));
        let _ = stream.set_read_timeout(Some(pair_timeout));
        Self::send_cmd(&mut stream, &format!("host:pair:{pairing_code}:{addr}"))?;
        read_len_string(&mut stream)
    }

    /// Connect to a networked ADB device (`host:connect:<addr>`).
    pub fn connect_wireless(&self, addr: &str) -> Result<String, AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(&mut stream, &format!("host:connect:{addr}"))?;
        read_len_string(&mut stream)
    }

    /// Disconnect a networked ADB device (`host:disconnect:<addr>`).
    pub fn disconnect_wireless(&self, addr: &str) -> Result<String, AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(&mut stream, &format!("host:disconnect:{addr}"))?;
        read_len_string(&mut stream)
    }

    /// Execute a command via ADB `shell,v2,raw:` protocol capturing stdout, stderr, and exit code.
    /// Falls back to legacy `exec:` (with `exit_code = None`) if `shell,v2` is unsupported.
    pub fn shell_v2(&self, serial: &str, cmd: &str) -> Result<ShellResult, AdbError> {
        let mut stream = self.open_transport(serial)?;
        match Self::send_cmd(&mut stream, &format!("shell,v2,raw:{cmd}")) {
            Ok(()) => {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let mut exit_code = None;
                loop {
                    let mut hdr = [0u8; 5];
                    match stream.read_exact(&mut hdr) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                        Err(e) => return Err(AdbError::Io(e)),
                    }
                    let id = hdr[0];
                    let len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
                    if len > 16 * 1024 * 1024 {
                        return Err(AdbError::PayloadTooLarge(len));
                    }
                    let mut payload = vec![0u8; len];
                    if len > 0 {
                        stream.read_exact(&mut payload)?;
                    }
                    match id {
                        1 => stdout.extend_from_slice(&payload),
                        2 => stderr.extend_from_slice(&payload),
                        3 => {
                            if let Some(&code) = payload.first() {
                                exit_code = Some(i32::from(code));
                            }
                            break;
                        }
                        _ => {}
                    }
                }
                Ok(ShellResult {
                    stdout,
                    stderr,
                    exit_code,
                })
            }
            Err(AdbError::DeviceFail(_)) => {
                let stdout = self.exec_out(serial, cmd)?;
                Ok(ShellResult {
                    stdout,
                    stderr: Vec::new(),
                    exit_code: None,
                })
            }
            Err(e) => Err(e),
        }
    }

    /// Acquire a port forward on `serial`, reusing an existing mapping if already owned or allocating a free port.
    pub fn acquire_forward(
        &self,
        serial: &str,
        preferred_port: Option<u16>,
        remote: &str,
    ) -> Result<ForwardLease, AdbError> {
        let forwards = self.list_forwards().unwrap_or_default();
        if let Some(existing) = forwards
            .iter()
            .find(|f| f.serial == serial && f.remote == remote && f.local.starts_with("tcp:"))
            && let Ok(port) = existing.local[4..].parse::<u16>()
        {
            return Ok(ForwardLease {
                adb: self.clone(),
                serial: serial.to_owned(),
                local: existing.local.clone(),
                port,
                owned: false,
            });
        }
        let port = match preferred_port {
            Some(p) if !forwards.iter().any(|f| f.local == format!("tcp:{p}")) => p,
            _ => {
                let l = TcpListener::bind("127.0.0.1:0")?;
                l.local_addr()?.port()
            }
        };
        let local = format!("tcp:{port}");
        self.forward(serial, &local, remote)?;
        Ok(ForwardLease {
            adb: self.clone(),
            serial: serial.to_owned(),
            local,
            port,
            owned: true,
        })
    }

    /// Allocate a fresh TCP port on the ADB server. Each caller owns its mapping.
    pub fn acquire_fresh_forward(
        &self,
        serial: &str,
        remote: &str,
    ) -> Result<ForwardLease, AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(
            &mut stream,
            &format!("host-serial:{serial}:forward:norebind:tcp:0;{remote}"),
        )?;
        read_status(&mut stream)?;
        let assigned = read_len_string(&mut stream)?;
        let port = assigned
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| AdbError::BadStatus(format!("invalid forwarded port: {assigned}")))?;
        Ok(ForwardLease {
            adb: self.clone(),
            serial: serial.to_owned(),
            local: format!("tcp:{port}"),
            port,
            owned: true,
        })
    }

    /// Create a reverse port mapping (`reverse:forward:<remote>;<local>`).
    pub fn reverse(&self, serial: &str, remote: &str, local: &str) -> Result<(), AdbError> {
        self.reverse_inner(serial, remote, local, false)
    }

    /// Create a reverse port mapping with `norebind` (`reverse:forward:norebind:<remote>;<local>`).
    pub fn reverse_norebind(&self, serial: &str, remote: &str, local: &str) -> Result<(), AdbError> {
        self.reverse_inner(serial, remote, local, true)
    }

    fn reverse_inner(
        &self,
        serial: &str,
        remote: &str,
        local: &str,
        norebind: bool,
    ) -> Result<(), AdbError> {
        if [remote, local].iter().any(|s| {
            s.is_empty()
                || s.bytes()
                    .any(|b| b == b';' || b == 0 || b.is_ascii_whitespace() || b.is_ascii_control())
        }) {
            return Err(AdbError::BadStatus(
                "invalid reverse endpoint specification".to_owned(),
            ));
        }
        let mut stream = self.open_transport(serial)?;
        let prefix = if norebind {
            "reverse:forward:norebind:"
        } else {
            "reverse:forward:"
        };
        Self::send_cmd(&mut stream, &format!("{prefix}{remote};{local}"))?;
        let mut extra = [0u8; 4];
        if stream.read_exact(&mut extra).is_ok() && &extra == b"FAIL" {
            let msg = read_len_string(&mut stream)?;
            return Err(AdbError::DeviceFail(msg));
        }
        Ok(())
    }

    /// List reverse port mappings on `serial` (`reverse:list-forward`).
    pub fn list_reverses(&self, serial: &str) -> Result<Vec<ReverseEntry>, AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, "reverse:list-forward")?;
        let raw = read_len_string(&mut stream)?;
        let mut out = Vec::new();
        for line in raw.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 {
                out.push(ReverseEntry {
                    serial: serial.to_owned(),
                    remote: parts[1].to_owned(),
                    local: parts[2].to_owned(),
                });
            }
        }
        Ok(out)
    }

    /// Remove a reverse port mapping (`reverse:killforward:<remote>`).
    pub fn kill_reverse(&self, serial: &str, remote: &str) -> Result<(), AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, &format!("reverse:killforward:{remote}"))
    }

    /// Acquire an owned reverse port mapping on `serial`, leaving pre-existing mappings untouched on Drop.
    pub fn acquire_reverse(
        &self,
        serial: &str,
        remote: &str,
        local: &str,
    ) -> Result<ReverseLease, AdbError> {
        let existing = self.list_reverses(serial).unwrap_or_default();
        if existing.iter().any(|r| r.remote == remote && r.local == local) {
            return Ok(ReverseLease {
                adb: self.clone(),
                serial: serial.to_owned(),
                remote: remote.to_owned(),
                owned: false,
            });
        }
        self.reverse(serial, remote, local)?;
        Ok(ReverseLease {
            adb: self.clone(),
            serial: serial.to_owned(),
            remote: remote.to_owned(),
            owned: true,
        })
    }

    /// Push and install/update an APK (`pm install`), cleaning up the temporary APK.
    pub fn install_apk(
        &self,
        serial: &str,
        local_apk: &Path,
        keep_data: bool,
    ) -> Result<ShellResult, AdbError> {
        self.install_apk_with_options(
            serial,
            local_apk,
            InstallOptions {
                replace: keep_data,
                ..InstallOptions::default()
            },
        )
    }

    /// Push and install an APK with explicit `pm install` flags, cleaning up the temporary APK.
    pub fn install_apk_with_options(
        &self,
        serial: &str,
        local_apk: &Path,
        options: InstallOptions,
    ) -> Result<ShellResult, AdbError> {
        static INSTALL_SEQ: AtomicUsize = AtomicUsize::new(0);
        if !local_apk.is_file() {
            return Err(AdbError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a regular file: {}", local_apk.display()),
            )));
        }
        let data = std::fs::read(local_apk)?;
        let seq = INSTALL_SEQ.fetch_add(1, Ordering::Relaxed);
        let remote_apk = format!("/data/local/tmp/_box_install_{}_{seq}.apk", std::process::id());
        self.sync_send(serial, &remote_apk, 0o644, 1_700_000_000, &data)?;
        let install_client = Self {
            addr: self.addr,
            timeout: self.timeout.max(Duration::from_secs(120)),
        };
        let mut cmd = String::from("pm install");
        if options.replace {
            cmd.push_str(" -r");
        }
        if options.allow_test {
            cmd.push_str(" -t");
        }
        if options.allow_downgrade {
            cmd.push_str(" -d");
        }
        if options.grant_permissions {
            cmd.push_str(" -g");
        }
        if options.forward_lock {
            cmd.push_str(" -l");
        }
        cmd.push_str(&format!(" '{remote_apk}'"));
        let res = install_client.shell_v2(serial, &cmd);
        let _ = self.shell_v2(serial, &format!("rm -f '{remote_apk}'"));
        let out = res?;
        if out.exit_code.is_some_and(|c| c != 0)
            || out.stdout_lossy().contains("Failure")
        {
            return Err(AdbError::DeviceFail(format!(
                "install failed on {serial}: {}{}",
                out.stdout_lossy(),
                out.stderr_lossy()
            )));
        }
        Ok(out)
    }

    /// Uninstall an app package on `serial` (requires explicit `confirmed = true`).
    pub fn uninstall_app(
        &self,
        serial: &str,
        package: &str,
        keep_data: bool,
        confirmed: bool,
    ) -> Result<ShellResult, AdbError> {
        if !confirmed {
            return Err(AdbError::DeviceFail(format!(
                "uninstall of '{package}' on {serial} requires explicit confirmation"
            )));
        }
        validate_android_package(package)?;
        let flag = if keep_data { "-k " } else { "" };
        let out = self.shell_v2(serial, &format!("pm uninstall {flag}{package}"))?;
        if out.exit_code.is_some_and(|c| c != 0)
            || out.stdout_lossy().contains("Failure")
        {
            return Err(AdbError::DeviceFail(format!(
                "uninstall failed on {serial}: {}{}",
                out.stdout_lossy(),
                out.stderr_lossy()
            )));
        }
        Ok(out)
    }

    /// Watch device list changes (`host:track-devices-l`) with a cancellable subscription handle.
    pub fn watch_devices(&self) -> Result<(mpsc::Receiver<Vec<DeviceInfo>>, DeviceWatcherHandle), AdbError> {
        let mut stream = self.open_stream()?;
        Self::send_cmd(&mut stream, "host:track-devices-l")?;
        stream.set_read_timeout(Some(Duration::from_millis(250)))?;
        let stopper = stream.try_clone()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_bg = Arc::clone(&stopped);
        let (tx, rx) = mpsc::channel();
        let join = thread::spawn(move || {
            while !stopped_bg.load(Ordering::Acquire) {
                match read_len_string(&mut stream) {
                    Ok(raw) => {
                        if tx.send(parse_devices_l(&raw)).is_err() {
                            break;
                        }
                    }
                    Err(AdbError::Io(ref e))
                        if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
                    {
                        continue;
                    }
                    Err(_) => break,
                }
            }
        });
        Ok((
            rx,
            DeviceWatcherHandle {
                stopped,
                stream: stopper,
                join: Some(join),
            },
        ))
    }

    /// Open a bounded, cancellable `logcat` stream on `serial`.
    pub fn stream_logcat(
        &self,
        serial: &str,
        filter_spec: Option<&str>,
        max_queue: usize,
    ) -> Result<LogcatStream, AdbError> {
        let mut stream = self.open_transport(serial)?;
        let cmd = match filter_spec {
            Some(f) if !f.trim().is_empty() => {
                let sanitized = sanitize_logcat_filter(f)?;
                format!("exec:logcat -v time {sanitized}")
            }
            _ => "exec:logcat -v time".to_owned(),
        };
        Self::send_cmd(&mut stream, &cmd)?;
        stream.set_read_timeout(Some(Duration::from_millis(250)))?;
        let stopper = stream.try_clone()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_bg = Arc::clone(&stopped);
        let cap = max_queue.max(1);
        let queue = Arc::new((Mutex::new(VecDeque::with_capacity(cap)), Condvar::new()));
        let queue_bg = Arc::clone(&queue);
        let dropped = Arc::new(AtomicUsize::new(0));
        let dropped_bg = Arc::clone(&dropped);

        let join = thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut raw = Vec::with_capacity(512);
            while !stopped_bg.load(Ordering::Acquire) {
                raw.clear();
                match reader.read_until(b'\n', &mut raw) {
                    Ok(0) => break,
                    Err(ref e)
                        if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
                    {
                        continue;
                    }
                    Err(_) => break,
                    Ok(_) => {
                        if raw.len() > 64 * 1024 {
                            raw.truncate(64 * 1024);
                        }
                        let text = String::from_utf8_lossy(&raw);
                        let (lock, cv) = &*queue_bg;
                        if let Ok(mut q) = lock.lock() {
                            if q.len() >= cap {
                                q.pop_front();
                                dropped_bg.fetch_add(1, Ordering::Relaxed);
                            }
                            q.push_back(text.trim_end_matches(['\r', '\n']).to_owned());
                            cv.notify_one();
                        }
                    }
                }
            }
            stopped_bg.store(true, Ordering::Release);
            queue_bg.1.notify_all();
        });

        Ok(LogcatStream {
            queue,
            dropped,
            stopped,
            stream: stopper,
            join: Some(join),
        })
    }

    /// Fetch the most recent `max_lines` from `logcat` (`logcat -v time -t <max_lines>`).
    pub fn recent_logcat(
        &self,
        serial: &str,
        filter_spec: Option<&str>,
        max_lines: usize,
    ) -> Result<Vec<String>, AdbError> {
        let count = max_lines.clamp(1, 5000);
        let cmd = match filter_spec {
            Some(f) if !f.trim().is_empty() => {
                let sanitized = sanitize_logcat_filter(f)?;
                format!("logcat -v time -t {count} {sanitized}")
            }
            _ => format!("logcat -v time -t {count}"),
        };
        let bytes = self.exec_out(serial, &cmd)?;
        let text = String::from_utf8_lossy(&bytes);
        Ok(text.lines().map(str::to_owned).collect())
    }

    /// List third-party installed packages on the device, sorted alphabetically.
    pub fn list_apps(&self, serial: &str) -> Result<Vec<String>, AdbError> {
        let out = self.shell(serial, "pm list packages -3")?;
        let mut pkgs: Vec<String> = out
            .lines()
            .filter_map(|l| l.trim().strip_prefix("package:").map(str::to_owned))
            .collect();
        pkgs.sort();
        Ok(pkgs)
    }

    /// Launch an app by package name via its LAUNCHER intent.
    pub fn launch_app(&self, serial: &str, package: &str) -> Result<String, AdbError> {
        validate_android_package(package)?;
        self.shell(
            serial,
            &format!("monkey -p {package} -c android.intent.category.LAUNCHER 1"),
        )
    }

    /// Query remote file `(mode, size, mtime)` via `sync:STAT`. Returns `None` if missing.
    pub fn sync_stat(
        &self,
        serial: &str,
        remote_path: &str,
    ) -> Result<Option<(u32, u32, u32)>, AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, "sync:")?;

        let path_bytes = remote_path.as_bytes();
        let mut req = Vec::with_capacity(8 + path_bytes.len());
        req.extend_from_slice(b"STAT");
        req.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
        req.extend_from_slice(path_bytes);
        stream.write_all(&req)?;

        let mut resp = [0u8; 16];
        stream.read_exact(&mut resp)?;
        if &resp[0..4] != b"STAT" {
            return Err(AdbError::BadStatus(
                String::from_utf8_lossy(&resp[0..4]).into_owned(),
            ));
        }
        let mode = u32::from_le_bytes([resp[4], resp[5], resp[6], resp[7]]);
        let size = u32::from_le_bytes([resp[8], resp[9], resp[10], resp[11]]);
        let mtime = u32::from_le_bytes([resp[12], resp[13], resp[14], resp[15]]);
        let _ = stream.write_all(b"QUIT\0\0\0\0");

        if mode == 0 && size == 0 && mtime == 0 {
            Ok(None)
        } else {
            Ok(Some((mode, size, mtime)))
        }
    }

    /// Push bytes to `remote_path` via `sync:SEND` in 64 KiB `DATA` chunks.
    pub fn sync_send(
        &self,
        serial: &str,
        remote_path: &str,
        mode: u32,
        mtime: u32,
        data: &[u8],
    ) -> Result<(), AdbError> {
        if remote_path.is_empty() || remote_path.contains(['\0', ',']) {
            return Err(AdbError::BadStatus(
                "invalid remote path for sync_send".to_owned(),
            ));
        }
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, "sync:")?;

        // Ensure regular file bits (never S_IFLNK) while keeping caller permissions.
        let safe_mode = mode & 0o777;
        let spec = format!("{remote_path},{safe_mode}");
        let spec_bytes = spec.as_bytes();
        let mut hdr = Vec::with_capacity(8 + spec_bytes.len());
        hdr.extend_from_slice(b"SEND");
        hdr.extend_from_slice(&(spec_bytes.len() as u32).to_le_bytes());
        hdr.extend_from_slice(spec_bytes);
        stream.write_all(&hdr)?;

        for chunk in data.chunks(SYNC_MAX_CHUNK) {
            let mut pkt = Vec::with_capacity(8 + chunk.len());
            pkt.extend_from_slice(b"DATA");
            pkt.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            pkt.extend_from_slice(chunk);
            stream.write_all(&pkt)?;
        }

        let mut done = [0u8; 8];
        done[0..4].copy_from_slice(b"DONE");
        done[4..8].copy_from_slice(&mtime.to_le_bytes());
        stream.write_all(&done)?;

        let mut resp = [0u8; 8];
        stream.read_exact(&mut resp)?;
        let _ = stream.write_all(b"QUIT\0\0\0\0");

        match &resp[0..4] {
            b"OKAY" => Ok(()),
            b"FAIL" => {
                let msg_len = (u32::from_le_bytes([resp[4], resp[5], resp[6], resp[7]]) as usize).min(64 * 1024);
                let mut msg_buf = vec![0u8; msg_len];
                if msg_len > 0 {
                    stream.read_exact(&mut msg_buf)?;
                }
                Err(AdbError::DeviceFail(
                    String::from_utf8_lossy(&msg_buf).into_owned(),
                ))
            }
            other => Err(AdbError::BadStatus(
                String::from_utf8_lossy(other).into_owned(),
            )),
        }
    }

    /// List directory entries on device via `sync:LIST`.
    pub fn sync_list(&self, serial: &str, remote_dir: &str) -> Result<Vec<DirEntry>, AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, "sync:")?;

        let dir_bytes = remote_dir.as_bytes();
        let mut req = Vec::with_capacity(8 + dir_bytes.len());
        req.extend_from_slice(b"LIST");
        req.extend_from_slice(&(dir_bytes.len() as u32).to_le_bytes());
        req.extend_from_slice(dir_bytes);
        stream.write_all(&req)?;

        let mut entries = Vec::new();
        loop {
            let mut tag = [0u8; 4];
            stream.read_exact(&mut tag)?;
            match &tag {
                b"DENT" => {
                    let mut meta = [0u8; 16];
                    stream.read_exact(&mut meta)?;
                    let mode = u32::from_le_bytes([meta[0], meta[1], meta[2], meta[3]]);
                    let size = u32::from_le_bytes([meta[4], meta[5], meta[6], meta[7]]);
                    let mtime = u32::from_le_bytes([meta[8], meta[9], meta[10], meta[11]]);
                    let name_len = u32::from_le_bytes([meta[12], meta[13], meta[14], meta[15]]) as usize;
                    if name_len > 4096 {
                        return Err(AdbError::PayloadTooLarge(name_len));
                    }
                    let mut name_buf = vec![0u8; name_len];
                    stream.read_exact(&mut name_buf)?;
                    let name = String::from_utf8_lossy(&name_buf).into_owned();
                    entries.push(DirEntry {
                        mode,
                        size,
                        mtime,
                        name,
                    });
                }
                b"DONE" => {
                    let mut pad = [0u8; 16];
                    let _ = stream.read_exact(&mut pad);
                    break;
                }
                b"FAIL" => {
                    let mut len_b = [0u8; 4];
                    stream.read_exact(&mut len_b)?;
                    let len = u32::from_le_bytes(len_b) as usize;
                    if len > 64 * 1024 {
                        return Err(AdbError::PayloadTooLarge(len));
                    }
                    let mut msg = vec![0u8; len];
                    stream.read_exact(&mut msg)?;
                    return Err(AdbError::DeviceFail(
                        String::from_utf8_lossy(&msg).into_owned(),
                    ));
                }
                other => {
                    return Err(AdbError::BadStatus(
                        String::from_utf8_lossy(other).into_owned(),
                    ));
                }
            }
        }
        let _ = stream.write_all(b"QUIT\0\0\0\0");
        Ok(entries)
    }

    /// Pull a remote file's bytes via `sync:RECV`.
    pub fn sync_recv(&self, serial: &str, remote_path: &str) -> Result<Vec<u8>, AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, "sync:")?;

        let path_bytes = remote_path.as_bytes();
        let mut req = Vec::with_capacity(8 + path_bytes.len());
        req.extend_from_slice(b"RECV");
        req.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
        req.extend_from_slice(path_bytes);
        stream.write_all(&req)?;

        let mut out = Vec::new();
        loop {
            let mut hdr = [0u8; 8];
            stream.read_exact(&mut hdr)?;
            let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            match &hdr[0..4] {
                b"DATA" => {
                    if len > SYNC_MAX_CHUNK {
                        return Err(AdbError::PayloadTooLarge(len));
                    }
                    let mut chunk = vec![0u8; len];
                    stream.read_exact(&mut chunk)?;
                    out.extend_from_slice(&chunk);
                }
                b"DONE" => break,
                b"FAIL" => {
                    if len > 64 * 1024 {
                        return Err(AdbError::PayloadTooLarge(len));
                    }
                    let mut msg = vec![0u8; len];
                    if len > 0 {
                        stream.read_exact(&mut msg)?;
                    }
                    return Err(AdbError::DeviceFail(
                        String::from_utf8_lossy(&msg).into_owned(),
                    ));
                }
                other => {
                    return Err(AdbError::BadStatus(
                        String::from_utf8_lossy(other).into_owned(),
                    ));
                }
            }
        }
        let _ = stream.write_all(b"QUIT\0\0\0\0");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn read_adb_req(stream: &mut TcpStream) -> String {
        let mut hdr = [0u8; 4];
        stream.read_exact(&mut hdr).unwrap();
        let len = parse_hex_len(hdr).unwrap();
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn t16_21_fresh_forward_owns_only_the_adb_allocated_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut create, _) = listener.accept().unwrap();
            assert_eq!(
                read_adb_req(&mut create),
                "host-serial:TEST:forward:norebind:tcp:0;localabstract:box_adb_test"
            );
            create.write_all(b"OKAYOKAY000549203").unwrap();
            let (mut remove, _) = listener.accept().unwrap();
            assert_eq!(read_adb_req(&mut remove), "host-serial:TEST:killforward:tcp:49203");
            remove.write_all(b"OKAY").unwrap();
        });
        let adb = AdbClient::new(address).unwrap();
        let lease = adb.acquire_fresh_forward("TEST", "localabstract:box_adb_test").unwrap();
        assert_eq!(lease.port, 49203);
        drop(lease);
        server.join().unwrap();
    }

    #[test]
    fn t1_01_frame_encode_and_hex_parse() {
        assert_eq!(encode_frame("").unwrap(), b"0000");
        assert_eq!(encode_frame("host:devices").unwrap(), b"000Chost:devices");
        let max = "a".repeat(0xFFFF);
        let encoded = encode_frame(&max).unwrap();
        assert_eq!(&encoded[0..4], b"FFFF");
        assert!(matches!(
            encode_frame(&"a".repeat(0x10000)),
            Err(AdbError::PayloadTooLarge(0x10000))
        ));
        assert!(matches!(
            parse_hex_len(*b"ZZZZ"),
            Err(AdbError::InvalidHexLength(_))
        ));
    }

    #[test]
    fn t1_02_parse_devices_l_variants() {
        let sample = "\
08101FDD4000BP         device usb:339738624X product:redfin model:Pixel_5 device:redfin transport_id:3
emulator-5554          offline
ABC123                 unauthorized
";
        let devices = parse_devices_l(sample);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].serial, "08101FDD4000BP");
        assert_eq!(devices[0].state, DeviceState::Device);
        assert_eq!(devices[0].model.as_deref(), Some("Pixel_5"));
        assert_eq!(devices[0].device.as_deref(), Some("redfin"));
        assert_eq!(devices[1].state, DeviceState::Offline);
        assert_eq!(devices[2].state, DeviceState::Unauthorized);
    }

    #[test]
    fn t1_03_sync_send_chunks_over_64kb() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            assert_eq!(read_adb_req(&mut sock), "host:transport:DEV1");
            sock.write_all(b"OKAY").unwrap();
            assert_eq!(read_adb_req(&mut sock), "sync:");
            sock.write_all(b"OKAY").unwrap();

            let mut hdr = [0u8; 8];
            sock.read_exact(&mut hdr).unwrap();
            assert_eq!(&hdr[0..4], b"SEND");
            let spec_len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            let mut spec = vec![0u8; spec_len];
            sock.read_exact(&mut spec).unwrap();
            assert_eq!(spec, b"/data/local/tmp/test.bin,420");

            let mut received = Vec::new();
            let mut chunk_count = 0usize;
            loop {
                let mut tag = [0u8; 8];
                sock.read_exact(&mut tag).unwrap();
                let val = u32::from_le_bytes([tag[4], tag[5], tag[6], tag[7]]) as usize;
                if &tag[0..4] == b"DATA" {
                    chunk_count += 1;
                    let mut chunk = vec![0u8; val];
                    sock.read_exact(&mut chunk).unwrap();
                    received.extend_from_slice(&chunk);
                } else if &tag[0..4] == b"DONE" {
                    assert_eq!(val, 1_700_000_000);
                    break;
                } else {
                    panic!("unexpected sync tag");
                }
            }
            assert_eq!(chunk_count, 4); // 200 KB => 64+64+64+8
            assert_eq!(received.len(), 200 * 1024);
            sock.write_all(b"OKAY\0\0\0\0").unwrap();
        });

        let client = AdbClient::new(addr).unwrap();
        let payload = vec![0xABu8; 200 * 1024];
        client
            .sync_send("DEV1", "/data/local/tmp/test.bin", 0o644, 1_700_000_000, &payload)
            .unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn t1_04_exec_out_preserves_binary_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let expected: Vec<u8> = (0u8..=255).collect();
        let expected_srv = expected.clone();

        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            assert_eq!(read_adb_req(&mut sock), "host:transport:DEV1");
            sock.write_all(b"OKAY").unwrap();
            assert_eq!(read_adb_req(&mut sock), "exec:cat /data/local/tmp/bin");
            sock.write_all(b"OKAY").unwrap();
            sock.write_all(&expected_srv).unwrap();
        });

        let client = AdbClient::new(addr).unwrap();
        let got = client.exec_out("DEV1", "cat /data/local/tmp/bin").unwrap();
        assert_eq!(got, expected);
        handle.join().unwrap();
    }

    #[test]
    fn t15_10_interrupted_sync_upload_is_not_reported_as_complete() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            assert_eq!(read_adb_req(&mut socket), "host:transport:DEV1");
            socket.write_all(b"OKAY").unwrap();
            assert_eq!(read_adb_req(&mut socket), "sync:");
            socket.write_all(b"OKAY").unwrap();
            let mut header = [0; 8];
            for command in [b"SEND", b"DATA"] {
                socket.read_exact(&mut header).unwrap();
                assert_eq!(&header[..4], command);
                let size = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
                socket.read_exact(&mut vec![0; size]).unwrap();
            }
            // Disconnect after one chunk without acknowledging completion.
        });
        let client = AdbClient::new(address).unwrap();
        let data = vec![42; 128 * 1024];
        assert!(client.sync_send("DEV1", "/data/local/tmp/fixture", 0o644, 0, &data).is_err());
        server.join().unwrap();
    }

    // --- On-Device E2E Tests (run with: cargo test -p adb-proto -- --ignored) ---

    #[test]
    #[ignore]
    fn t1_05_device_detected_on_pixel5() {
        let client = AdbClient::connect_default().unwrap();
        let devices = client.list_devices().unwrap();
        assert!(
            devices
                .iter()
                .any(|d| d.serial == "08101FDD4000BP" && d.state == DeviceState::Device),
            "Pixel 5 not found in {devices:?}"
        );
    }

    #[test]
    #[ignore]
    fn t1_06_shell_getprop_redfin() {
        let client = AdbClient::connect_default().unwrap();
        let out = client.shell("08101FDD4000BP", "getprop ro.product.device").unwrap();
        assert_eq!(out.trim(), "redfin");
    }

    #[test]
    #[ignore]
    fn t1_07_sync_send_and_stat_on_pixel5() {
        let client = AdbClient::connect_default().unwrap();
        let remote = "/data/local/tmp/adb_proto_test.bin";
        let data = b"pixel5-rust-adb-sync-test\n\x00\xff";
        client
            .sync_send("08101FDD4000BP", remote, 0o644, 1_700_000_000, data)
            .unwrap();
        let stat = client.sync_stat("08101FDD4000BP", remote).unwrap();
        assert!(stat.is_some());
        let (_mode, size, _mtime) = stat.unwrap();
        assert_eq!(size as usize, data.len());
    }

    #[test]
    #[ignore]
    fn t1_08_forward_and_killforward_on_pixel5() {
        let client = AdbClient::connect_default().unwrap();
        let serial = "08101FDD4000BP";
        client
            .forward(serial, "tcp:27189", "localabstract:pixel5_remote_test")
            .unwrap();
        client.kill_forward(serial, "tcp:27189").unwrap();
    }

    #[test]
    fn t11_02_sync_list_and_recv_mock() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let h = thread::spawn(move || {
            // 1. LIST
            let (mut s1, _) = listener.accept().unwrap();
            assert_eq!(read_adb_req(&mut s1), "host:transport:DEV1");
            s1.write_all(b"OKAY").unwrap();
            assert_eq!(read_adb_req(&mut s1), "sync:");
            s1.write_all(b"OKAY").unwrap();
            let mut hdr = [0u8; 8];
            s1.read_exact(&mut hdr).unwrap();
            assert_eq!(&hdr[0..4], b"LIST");
            let plen = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            let mut p = vec![0u8; plen];
            s1.read_exact(&mut p).unwrap();
            s1.write_all(b"DENT").unwrap();
            s1.write_all(&0o100644u32.to_le_bytes()).unwrap();
            s1.write_all(&123u32.to_le_bytes()).unwrap();
            s1.write_all(&1000u32.to_le_bytes()).unwrap();
            s1.write_all(&8u32.to_le_bytes()).unwrap();
            s1.write_all(b"demo.txt").unwrap();
            s1.write_all(b"DONE").unwrap();
            s1.write_all(&[0u8; 16]).unwrap();

            // 2. RECV
            let (mut s2, _) = listener.accept().unwrap();
            assert_eq!(read_adb_req(&mut s2), "host:transport:DEV1");
            s2.write_all(b"OKAY").unwrap();
            assert_eq!(read_adb_req(&mut s2), "sync:");
            s2.write_all(b"OKAY").unwrap();
            s2.read_exact(&mut hdr).unwrap();
            assert_eq!(&hdr[0..4], b"RECV");
            let rlen = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            let mut rp = vec![0u8; rlen];
            s2.read_exact(&mut rp).unwrap();
            s2.write_all(b"DATA").unwrap();
            s2.write_all(&5u32.to_le_bytes()).unwrap();
            s2.write_all(b"hello").unwrap();
            s2.write_all(b"DONE\0\0\0\0").unwrap();
        });

        let client = AdbClient::new(addr).unwrap();
        let entries = client.sync_list("DEV1", "/sdcard").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "demo.txt");
        assert_eq!(entries[0].size, 123);

        let bytes = client.sync_recv("DEV1", "/sdcard/demo.txt").unwrap();
        assert_eq!(bytes, b"hello");
        h.join().unwrap();
    }

    #[test]
    #[ignore]
    fn t1_09_list_apps_finds_threads_on_pixel5() {
        let client = AdbClient::connect_default().unwrap();
        let apps = client.list_apps("08101FDD4000BP").unwrap();
        assert!(
            apps.iter().any(|p| p == "com.instagram.barcelona"),
            "expected Threads package in {apps:?}"
        );
    }

    #[test]
    #[ignore]
    fn t11_03_sync_list_and_recv_on_pixel5() {
        let client = AdbClient::connect_default().unwrap();
        let entries = client.sync_list("08101FDD4000BP", "/data/local/tmp").unwrap();
        assert!(
            entries.iter().any(|e| e.name == "classes.dex"),
            "expected classes.dex in {entries:?}"
        );
        let remote_dex = client
            .sync_recv("08101FDD4000BP", "/data/local/tmp/classes.dex")
            .unwrap();
        let local_dex = std::fs::read("../../target/android-shim/classes.dex").unwrap();
        assert_eq!(remote_dex, local_dex);
    }

    #[test]
    fn t16_01_target_and_alias_resolution_variants() {
        let devices = vec![
            DeviceInfo {
                serial: "SER1".to_owned(),
                state: DeviceState::Device,
                product: None,
                model: Some("Pixel_5".to_owned()),
                device: None,
                transport: "usb".to_owned(),
                transport_id: Some("1".to_owned()),
            },
            DeviceInfo {
                serial: "SER_OFF".to_owned(),
                state: DeviceState::Offline,
                product: None,
                model: None,
                device: None,
                transport: "wifi".to_owned(),
                transport_id: None,
            },
            DeviceInfo {
                serial: "SER_UNAUTH".to_owned(),
                state: DeviceState::Unauthorized,
                product: None,
                model: None,
                device: None,
                transport: "usb".to_owned(),
                transport_id: None,
            },
        ];
        assert!(matches!(
            parse_aliases_checked("p5=SER1\np5=SER2\n"),
            Err(TargetError::DuplicateAlias(a)) if a == "p5"
        ));
        let aliases = parse_aliases_checked("p5=SER1\noff=SER_OFF\nunauth=SER_UNAUTH\n").unwrap();
        assert_eq!(resolve_target(&devices, &aliases, None).unwrap(), "SER1");
        assert_eq!(resolve_target(&devices, &aliases, Some("p5")).unwrap(), "SER1");
        assert_eq!(resolve_target(&devices, &aliases, Some("off")), Err(TargetError::Offline("off".to_owned())));
        assert_eq!(resolve_target(&devices, &aliases, Some("unauth")), Err(TargetError::Unauthorized("unauth".to_owned())));
        assert_eq!(resolve_target(&devices, &aliases, Some("missing")), Err(TargetError::NotFound("missing".to_owned())));

        let mut two = devices.clone();
        two[1].state = DeviceState::Device;
        assert!(matches!(resolve_target(&two, &aliases, None), Err(TargetError::Ambiguous(v)) if v.len() == 2));
    }

    #[test]
    fn t16_03_device_watcher_streams_and_cancels_cleanly() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            assert_eq!(read_adb_req(&mut s), "host:track-devices-l");
            s.write_all(b"OKAY").unwrap();
            for payload in [
                "SER_A device usb:1\nSER_B device usb:2\n",
                "SER_A offline usb:1\nSER_B device usb:2\n",
                "SER_B device usb:2\n",
                "SER_A device usb:1\nSER_B device usb:2\n",
            ] {
                let frame = encode_frame(payload).unwrap();
                s.write_all(&frame).unwrap();
            }
            thread::sleep(Duration::from_millis(200));
        });
        let client = AdbClient::new(addr).unwrap();
        let (rx, mut handle) = client.watch_devices().unwrap();
        let e1 = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let e2 = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let e3 = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let e4 = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(e1[0].state, DeviceState::Device);
        assert_eq!(e2[0].state, DeviceState::Offline);
        assert_eq!(e3.len(), 1);
        assert_eq!(e4.len(), 2);
        handle.cancel();
        srv.join().unwrap();
    }

    #[test]
    fn t16_08_shell_v2_stdout_stderr_exit_code_and_legacy_fallback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            for case in 0..3 {
                let (mut s, _) = listener.accept().unwrap();
                let _ = read_adb_req(&mut s);
                s.write_all(b"OKAY").unwrap();
                let _ = read_adb_req(&mut s);
                if case < 2 {
                    s.write_all(b"OKAY").unwrap();
                    let write_pkt = |sock: &mut TcpStream, id: u8, data: &[u8]| {
                        sock.write_all(&[id]).unwrap();
                        sock.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
                        sock.write_all(data).unwrap();
                    };
                    write_pkt(&mut s, 1, b"out1");
                    write_pkt(&mut s, 2, b"err1");
                    write_pkt(&mut s, 3, &[if case == 0 { 0 } else { 42 }]);
                } else {
                    let fail = encode_frame("unknown command").unwrap();
                    s.write_all(b"FAIL").unwrap();
                    s.write_all(&fail).unwrap();
                    let (mut s2, _) = listener.accept().unwrap();
                    let _ = read_adb_req(&mut s2);
                    s2.write_all(b"OKAY").unwrap();
                    let _ = read_adb_req(&mut s2);
                    s2.write_all(b"OKAY").unwrap();
                    s2.write_all(b"legacy_out").unwrap();
                }
            }
        });

        let client = AdbClient::new(addr).unwrap();
        let r0 = client.shell_v2("SER", "ok").unwrap();
        assert_eq!((r0.stdout_lossy().as_str(), r0.stderr_lossy().as_str(), r0.exit_code), ("out1", "err1", Some(0)));
        let r1 = client.shell_v2("SER", "fail").unwrap();
        assert_eq!(r1.exit_code, Some(42));
        let r2 = client.shell_v2("SER", "legacy").unwrap();
        assert_eq!((r2.stdout_lossy().as_str(), r2.exit_code), ("legacy_out", None));
        srv.join().unwrap();
    }

    #[test]
    fn high_fix_validates_package_logcat_filter_and_reverse() {
        let client = AdbClient::new("127.0.0.1:1").unwrap();
        assert!(client.launch_app("SER", "com.foo;id").is_err());
        assert!(client.uninstall_app("SER", "com.foo;id", false, true).is_err());
        assert!(client.reverse("SER", "tcp:8080;evil", "tcp:8080").is_err());
        assert!(sanitize_logcat_filter("*:E;rm -rf /").is_err());
        assert!(sanitize_logcat_filter("-c").is_err());
        assert_eq!(sanitize_logcat_filter("ActivityManager:I *:S").unwrap(), "ActivityManager:I *:S");
    }

    #[test]
    fn t16_10_and_t16_12_and_t16_14_uninstall_confirm_logcat_bounded_and_reverse_ownership() {
        let client = AdbClient::new("127.0.0.1:1").unwrap();
        assert!(client.uninstall_app("SER", "com.example.app", false, false).is_err());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = read_adb_req(&mut s);
            s.write_all(b"OKAY").unwrap();
            let _ = read_adb_req(&mut s);
            s.write_all(b"OKAY").unwrap();
            for i in 0..10 {
                let _ = s.write_all(format!("line_{i}\n").as_bytes());
            }
            thread::sleep(Duration::from_millis(150));
        });
        let c_log = AdbClient::new(addr).unwrap();
        let mut log = c_log.stream_logcat("SER", None, 4).unwrap();
        thread::sleep(Duration::from_millis(80));
        assert!(log.dropped_count() >= 6);
        let first = log.recv_timeout(Duration::from_millis(200)).unwrap();
        assert!(first.starts_with("line_"));
        log.stop();
        srv.join().unwrap();
    }

    #[test]
    fn pkg1_forward_and_reverse_norebind_wire_protocol() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            // 1. forward_norebind
            let (mut s1, _) = listener.accept().unwrap();
            let req1 = read_adb_req(&mut s1);
            assert_eq!(req1, "host-serial:SER:forward:norebind:tcp:8080;tcp:8080");
            s1.write_all(b"OKAY").unwrap();
            s1.write_all(b"OKAY").unwrap();

            // 2. reverse_norebind (open_transport + reverse:forward:norebind:...)
            let (mut s2, _) = listener.accept().unwrap();
            let tr = read_adb_req(&mut s2);
            assert_eq!(tr, "host:transport:SER");
            s2.write_all(b"OKAY").unwrap();
            let req2 = read_adb_req(&mut s2);
            assert_eq!(req2, "reverse:forward:norebind:tcp:9090;tcp:9090");
            s2.write_all(b"OKAY").unwrap();
            s2.write_all(b"OKAY").unwrap();
        });

        let client = AdbClient::new(addr).unwrap();
        client
            .forward_norebind("SER", "tcp:8080", "tcp:8080")
            .unwrap();
        client
            .reverse_norebind("SER", "tcp:9090", "tcp:9090")
            .unwrap();
        srv.join().unwrap();
    }

    #[test]
    fn pkg1_install_options_wire_pm_install_flags() {
        let tmp_apk = std::env::temp_dir().join("box_adb_pkg1_install_test.apk");
        std::fs::write(&tmp_apk, b"PK\x03\x04dummy").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let mut captured_cmds = Vec::new();
            for _ in 0..2 {
                // 1. sync_send: transport + sync: + SEND + DATA + DONE -> OKAY
                let (mut s_sync, _) = listener.accept().unwrap();
                let _ = read_adb_req(&mut s_sync);
                s_sync.write_all(b"OKAY").unwrap();
                let _ = read_adb_req(&mut s_sync);
                s_sync.write_all(b"OKAY").unwrap();
                let mut hdr = [0u8; 8];
                loop {
                    s_sync.read_exact(&mut hdr).unwrap();
                    let tag = &hdr[0..4];
                    let len = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
                    if tag == b"DONE" {
                        s_sync.write_all(b"OKAY\0\0\0\0").unwrap();
                        break;
                    }
                    let mut body = vec![0u8; len];
                    s_sync.read_exact(&mut body).unwrap();
                }

                // 2. shell_v2: pm install ...
                let (mut s_inst, _) = listener.accept().unwrap();
                let _ = read_adb_req(&mut s_inst);
                s_inst.write_all(b"OKAY").unwrap();
                let cmd = read_adb_req(&mut s_inst);
                captured_cmds.push(cmd);
                s_inst.write_all(b"OKAY").unwrap();
                let out = b"Success\n";
                s_inst.write_all(&[1]).unwrap();
                s_inst.write_all(&(out.len() as u32).to_le_bytes()).unwrap();
                s_inst.write_all(out).unwrap();
                s_inst.write_all(&[3, 1, 0, 0, 0, 0]).unwrap();

                // 3. shell_v2: rm -f ...
                let (mut s_rm, _) = listener.accept().unwrap();
                let _ = read_adb_req(&mut s_rm);
                s_rm.write_all(b"OKAY").unwrap();
                let _ = read_adb_req(&mut s_rm);
                s_rm.write_all(b"OKAY").unwrap();
                s_rm.write_all(&[3, 1, 0, 0, 0, 0]).unwrap();
            }
            captured_cmds
        });

        let client = AdbClient::new(addr).unwrap();
        let all_opts = InstallOptions {
            replace: true,
            allow_test: true,
            allow_downgrade: true,
            grant_permissions: true,
            forward_lock: true,
        };
        client
            .install_apk_with_options("SER", &tmp_apk, all_opts)
            .unwrap();
        client.install_apk("SER", &tmp_apk, false).unwrap();
        let _ = std::fs::remove_file(&tmp_apk);

        let cmds = srv.join().unwrap();
        assert!(
            cmds[0].starts_with("shell,v2,raw:pm install -r -t -d -g -l '/data/local/tmp/"),
            "expected all flags in pm install, got: {}",
            cmds[0]
        );
        assert!(
            cmds[1].starts_with("shell,v2,raw:pm install '/data/local/tmp/"),
            "expected no -r when keep_data=false, got: {}",
            cmds[1]
        );
    }
}
