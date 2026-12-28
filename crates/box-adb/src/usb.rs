//! Pure-Rust Direct USB ADB transport (`--direct-usb`) powered by `nusb` (zero `libusb` C dep).
//!
//! Discovers Android devices exposing the standard ADB USB interface
//! (`class=0xFF, subclass=0x42, protocol=0x01`) directly over USB without talking to the
//! Platform Tools ADB server (`127.0.0.1:5037`), and implements the 24-byte ADB USB packet layer.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::AdbError;

pub const ADB_USB_CLASS: u8 = 0xFF;
pub const ADB_USB_SUBCLASS: u8 = 0x42;
pub const ADB_USB_PROTOCOL: u8 = 0x01;

pub const CMD_CNXN: u32 = 0x4E58_4E43; // "CNXN"
pub const CMD_AUTH: u32 = 0x4854_5541; // "AUTH"
pub const CMD_OPEN: u32 = 0x4E45_504F; // "OPEN"
pub const CMD_OKAY: u32 = 0x5941_4B4F; // "OKAY"
pub const CMD_CLSE: u32 = 0x4553_4C43; // "CLSE"
pub const CMD_WRTE: u32 = 0x4554_5257; // "WRTE"

pub const ADB_PROTOCOL_VERSION: u32 = 0x0100_0001;
pub const ADB_MAX_PAYLOAD: u32 = 1024 * 1024;
pub const USB_HEADER_LEN: usize = 24;

/// `AUTH` packet types (`arg0`).
pub const AUTH_TOKEN: u32 = 1;
pub const AUTH_SIGNATURE: u32 = 2;
pub const AUTH_RSAPUBLICKEY: u32 = 3;

/// ADB shell protocol v2 packet ids (`shell,v2` service).
pub const SHELL_V2_STDIN: u8 = 0;
pub const SHELL_V2_STDOUT: u8 = 1;
pub const SHELL_V2_STDERR: u8 = 2;
pub const SHELL_V2_EXIT: u8 = 3;
pub const SHELL_V2_CLOSE_STDIN: u8 = 4;
pub const SHELL_V2_WINDOW_SIZE_CHANGE: u8 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbAdbDeviceInfo {
    pub serial: Option<String>,
    pub vendor_id: u16,
    pub product_id: u16,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub interface_number: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbUsbHeader {
    pub command: u32,
    pub arg0: u32,
    pub arg1: u32,
    pub data_length: u32,
    pub data_crc32: u32,
    pub magic: u32,
}

impl AdbUsbHeader {
    pub fn new(command: u32, arg0: u32, arg1: u32, payload: &[u8]) -> Self {
        Self {
            command,
            arg0,
            arg1,
            data_length: payload.len() as u32,
            data_crc32: payload_checksum(payload),
            magic: command ^ 0xFFFF_FFFF,
        }
    }

    pub fn encode(&self) -> [u8; USB_HEADER_LEN] {
        let mut out = [0u8; USB_HEADER_LEN];
        out[0..4].copy_from_slice(&self.command.to_le_bytes());
        out[4..8].copy_from_slice(&self.arg0.to_le_bytes());
        out[8..12].copy_from_slice(&self.arg1.to_le_bytes());
        out[12..16].copy_from_slice(&self.data_length.to_le_bytes());
        out[16..20].copy_from_slice(&self.data_crc32.to_le_bytes());
        out[20..24].copy_from_slice(&self.magic.to_le_bytes());
        out
    }

    pub fn decode(raw: &[u8; USB_HEADER_LEN]) -> Result<Self, AdbError> {
        let command = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let arg0 = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        let arg1 = u32::from_le_bytes(raw[8..12].try_into().unwrap());
        let data_length = u32::from_le_bytes(raw[12..16].try_into().unwrap());
        let data_crc32 = u32::from_le_bytes(raw[16..20].try_into().unwrap());
        let magic = u32::from_le_bytes(raw[20..24].try_into().unwrap());
        if magic != (command ^ 0xFFFF_FFFF) {
            return Err(AdbError::BadStatus("invalid ADB USB packet magic".to_owned()));
        }
        if data_length > ADB_MAX_PAYLOAD {
            return Err(AdbError::BadStatus(format!(
                "ADB USB payload too large: {data_length}"
            )));
        }
        Ok(Self {
            command,
            arg0,
            arg1,
            data_length,
            data_crc32,
            magic,
        })
    }
}

/// Legacy ADB USB header checksum (wrapping byte sum).
pub fn payload_checksum(data: &[u8]) -> u32 {
    data.iter().fold(0u32, |acc, &b| acc.wrapping_add(u32::from(b)))
}

/// Build an ADB USB `CNXN` banner packet (`host::features=shell_v2,cmd,stat_v2`).
pub fn build_cnxn_packet() -> (AdbUsbHeader, Vec<u8>) {
    let banner = b"host::features=shell_v2,cmd,stat_v2\0".to_vec();
    let hdr = AdbUsbHeader::new(CMD_CNXN, ADB_PROTOCOL_VERSION, ADB_MAX_PAYLOAD, &banner);
    (hdr, banner)
}

/// Result of the ADB USB `CNXN`/`AUTH` handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandshakeOutcome {
    /// The device accepted the connection.
    Connected {
        version: u32,
        max_payload: u32,
        banner: String,
    },
    /// The device asked for the host public key: the user must authorize this
    /// computer in the "Allow USB debugging?" dialog.
    AuthorizationRequired,
}

/// Sends ADB USB packets (the OUT bulk endpoint).
pub trait AdbUsbSender {
    /// Send one 24-byte ADB USB header followed by its payload.
    fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError>;
}

/// Receives ADB USB packets (the IN bulk endpoint).
pub trait AdbUsbReceiver {
    /// Receive one ADB USB packet (header + payload).
    fn recv_packet(&mut self) -> Result<(AdbUsbHeader, Vec<u8>), AdbError>;
}

/// Bidirectional ADB USB packet endpoint (the bulk endpoints of the ADB interface).
pub trait AdbUsbTransport: AdbUsbSender + AdbUsbReceiver {}

impl<T: AdbUsbSender + AdbUsbReceiver> AdbUsbTransport for T {}

/// Signs the ADB `AUTH` tokens with the host private key.
pub trait AdbTokenSigner {
    /// RSA PKCS#1 v1.5 SHA-1 signature of the 20-byte device token.
    fn sign_token(&self, token: &[u8]) -> Result<Vec<u8>, AdbError>;
    /// Android-encoded ADB public key (`adbkey.pub`), sent when the device asks for it.
    fn public_key(&self) -> Option<Vec<u8>> {
        None
    }
}

/// Run the `CNXN`/`AUTH` handshake over a USB transport until the device accepts
/// the connection or asks the user to authorize the host key.
pub fn perform_handshake(
    transport: &mut impl AdbUsbTransport,
    signer: &impl AdbTokenSigner,
) -> Result<HandshakeOutcome, AdbError> {
    let (header, banner) = build_cnxn_packet();
    transport.send_packet(&header, &banner)?;
    loop {
        let (header, payload) = transport.recv_packet()?;
        match header.command {
            CMD_CNXN => {
                return Ok(HandshakeOutcome::Connected {
                    version: header.arg0,
                    max_payload: header.arg1,
                    banner: String::from_utf8_lossy(&payload).into_owned(),
                });
            }
            CMD_AUTH => match header.arg0 {
                AUTH_TOKEN => {
                    let signature = signer.sign_token(&payload)?;
                    let header = AdbUsbHeader::new(CMD_AUTH, AUTH_SIGNATURE, 0, &signature);
                    transport.send_packet(&header, &signature)?;
                }
                AUTH_RSAPUBLICKEY => match signer.public_key() {
                    Some(mut public_key) => {
                        public_key.push(0);
                        let header =
                            AdbUsbHeader::new(CMD_AUTH, AUTH_RSAPUBLICKEY, 0, &public_key);
                        transport.send_packet(&header, &public_key)?;
                    }
                    None => return Ok(HandshakeOutcome::AuthorizationRequired),
                },
                other => {
                    return Err(AdbError::BadStatus(format!(
                        "unexpected ADB AUTH type {other} during USB handshake"
                    )));
                }
            },
            other => {
                return Err(AdbError::BadStatus(format!(
                    "unexpected ADB USB command {other:#010x} during handshake"
                )));
            }
        }
    }
}

/// ADB `AUTH` signer backed by the host RSA private key (`~/.android/adbkey`).
#[cfg(feature = "direct-usb")]
pub struct RsaAdbKeySigner {
    key: rsa::RsaPrivateKey,
    public_key: Option<Vec<u8>>,
}

#[cfg(feature = "direct-usb")]
impl RsaAdbKeySigner {
    /// Parse a PKCS#8 PEM private key (`adbkey` is stored as PEM).
    pub fn from_pkcs8_pem(pem: &str) -> Result<Self, AdbError> {
        use rsa::pkcs8::DecodePrivateKey;
        let key = rsa::RsaPrivateKey::from_pkcs8_pem(pem)
            .map_err(|error| AdbError::Config(format!("parse ADB private key: {error}")))?;
        Ok(Self {
            key,
            public_key: None,
        })
    }

    /// Parse a PKCS#8 DER private key.
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, AdbError> {
        use rsa::pkcs8::DecodePrivateKey;
        let key = rsa::RsaPrivateKey::from_pkcs8_der(der)
            .map_err(|error| AdbError::Config(format!("parse ADB private key: {error}")))?;
        Ok(Self {
            key,
            public_key: None,
        })
    }

    /// Load the ADB private key file and, when present, its `.pub` sibling.
    pub fn from_file(path: &std::path::Path) -> Result<Self, AdbError> {
        let data = std::fs::read(path)?;
        let mut signer = match std::str::from_utf8(&data) {
            Ok(text) if text.contains("BEGIN") => Self::from_pkcs8_pem(text)?,
            _ => Self::from_pkcs8_der(&data)?,
        };
        let public_path = std::path::PathBuf::from(format!("{}.pub", path.display()));
        if let Ok(line) = std::fs::read_to_string(public_path)
            && let Some(token) = line.split_whitespace().next()
        {
            signer.public_key = Some(token.as_bytes().to_vec());
        }
        Ok(signer)
    }
}

#[cfg(feature = "direct-usb")]
impl AdbTokenSigner for RsaAdbKeySigner {
    fn sign_token(&self, token: &[u8]) -> Result<Vec<u8>, AdbError> {
        use rsa::pkcs1v15::SigningKey;
        use rsa::signature::{SignatureEncoding, Signer};
        use sha1::Sha1;
        let signing_key = SigningKey::<Sha1>::new(self.key.clone());
        Ok(signing_key.sign(token).to_vec())
    }

    fn public_key(&self) -> Option<Vec<u8>> {
        self.public_key.clone()
    }
}

impl<T: AdbUsbSender + ?Sized> AdbUsbSender for &mut T {
    fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError> {
        (**self).send_packet(header, payload)
    }
}

impl<T: AdbUsbReceiver + ?Sized> AdbUsbReceiver for &mut T {
    fn recv_packet(&mut self) -> Result<(AdbUsbHeader, Vec<u8>), AdbError> {
        (**self).recv_packet()
    }
}

/// State of one stream inside [`AdbUsbMux`].
#[derive(Debug, Default)]
struct UsbStreamState {
    remote_id: Option<u32>,
    pending_acks: usize,
    incoming: std::collections::VecDeque<u8>,
    closed: bool,
}

/// Multiplexed ADB USB connection: `OPEN`/`OKAY`/`WRTE`/`CLSE` streams over one transport.
///
/// This is the host side of the ADB stream protocol: it opens services such as
/// `shell,v2,raw:<cmd>`, `localabstract:<name>` or `sync:`, and routes packets
/// to the right stream by local id.
pub struct AdbUsbMux<T: AdbUsbTransport> {
    transport: T,
    max_payload: usize,
    next_local_id: u32,
    streams: std::collections::BTreeMap<u32, UsbStreamState>,
}

impl<T: AdbUsbTransport> AdbUsbMux<T> {
    /// Wrap a connected transport (after [`perform_handshake`]). `max_payload` is
    /// the device's `CNXN` max payload.
    pub fn new(transport: T, max_payload: u32) -> Self {
        Self {
            transport,
            max_payload: (max_payload as usize).max(1),
            next_local_id: 0,
            streams: std::collections::BTreeMap::new(),
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Open a service and return its stream id once the device accepts it.
    pub fn open(&mut self, service: &str) -> Result<u32, AdbError> {
        let local_id = self.next_local_id;
        self.next_local_id += 1;
        self.streams.insert(local_id, UsbStreamState::default());
        let mut payload = service.as_bytes().to_vec();
        payload.push(0);
        self.send(CMD_OPEN, local_id, 0, &payload)?;
        loop {
            let state = &self.streams[&local_id];
            if state.remote_id.is_some() {
                return Ok(local_id);
            }
            if state.closed {
                return Err(AdbError::BadStatus(format!(
                    "stream closed while opening service {service:?}"
                )));
            }
            self.pump()?;
        }
    }

    /// Send data, waiting for the device acknowledgement after each packet.
    pub fn write(&mut self, stream_id: u32, mut data: &[u8]) -> Result<(), AdbError> {
        while !data.is_empty() {
            let len = data.len().min(self.max_payload);
            let (chunk, rest) = data.split_at(len);
            data = rest;
            let remote_id = self.remote_id(stream_id)?;
            {
                let state = self.streams.get_mut(&stream_id).unwrap();
                if state.closed {
                    return Err(AdbError::BadStatus(format!(
                        "stream {stream_id} is closed"
                    )));
                }
                state.pending_acks += 1;
            }
            self.send(CMD_WRTE, stream_id, remote_id, chunk)?;
            while self.streams[&stream_id].pending_acks > 0 {
                if self.streams[&stream_id].closed {
                    return Err(AdbError::BadStatus(format!(
                        "stream {stream_id} was closed while writing"
                    )));
                }
                self.pump()?;
            }
        }
        Ok(())
    }

    /// Read available data from a stream; `None` once it is closed and drained.
    pub fn read(&mut self, stream_id: u32) -> Result<Option<Vec<u8>>, AdbError> {
        loop {
            {
                let state = self
                    .streams
                    .get_mut(&stream_id)
                    .ok_or_else(|| AdbError::BadStatus(format!("unknown stream {stream_id}")))?;
                if !state.incoming.is_empty() {
                    return Ok(Some(state.incoming.drain(..).collect()));
                }
                if state.closed {
                    return Ok(None);
                }
            }
            self.pump()?;
        }
    }

    /// Close a stream, telling the device when its end is known.
    pub fn close(&mut self, stream_id: u32) -> Result<(), AdbError> {
        let state = self
            .streams
            .remove(&stream_id)
            .ok_or_else(|| AdbError::BadStatus(format!("unknown stream {stream_id}")))?;
        if let Some(remote_id) = state.remote_id
            && !state.closed
        {
            self.send(CMD_CLSE, stream_id, remote_id, &[])?;
        }
        Ok(())
    }

    fn remote_id(&self, stream_id: u32) -> Result<u32, AdbError> {
        self.streams
            .get(&stream_id)
            .and_then(|state| state.remote_id)
            .ok_or_else(|| AdbError::BadStatus(format!("stream {stream_id} is not open")))
    }

    fn send(&mut self, command: u32, arg0: u32, arg1: u32, payload: &[u8]) -> Result<(), AdbError> {
        let header = AdbUsbHeader::new(command, arg0, arg1, payload);
        self.transport.send_packet(&header, payload)
    }

    /// Read and dispatch one packet from the device.
    pub fn pump(&mut self) -> Result<(), AdbError> {
        let (header, payload) = self.transport.recv_packet()?;
        let local_id = header.arg1;
        match header.command {
            CMD_OKAY => {
                if let Some(state) = self.streams.get_mut(&local_id) {
                    state.remote_id.get_or_insert(header.arg0);
                    state.pending_acks = state.pending_acks.saturating_sub(1);
                }
            }
            CMD_WRTE => {
                if let Some(state) = self.streams.get_mut(&local_id) {
                    state.remote_id.get_or_insert(header.arg0);
                    state.incoming.extend(payload);
                    let ack = AdbUsbHeader::new(CMD_OKAY, local_id, header.arg0, &[]);
                    self.transport.send_packet(&ack, &[])?;
                }
            }
            CMD_CLSE => {
                if let Some(state) = self.streams.get_mut(&local_id) {
                    state.closed = true;
                }
            }
            CMD_OPEN => {
                // Host-side mux never accepts device-initiated streams.
                let close = AdbUsbHeader::new(CMD_CLSE, header.arg1, header.arg0, &[]);
                self.transport.send_packet(&close, &[])?;
            }
            other => {
                return Err(AdbError::BadStatus(format!(
                    "unexpected ADB USB stream command {other:#010x}"
                )));
            }
        }
        Ok(())
    }

    /// Run a command through the `shell,v2,raw:` service and collect its output.
    pub fn shell(&mut self, command: &str) -> Result<crate::shell::ShellResult, AdbError> {
        let stream = self.open(&format!("shell,v2,raw:{command}"))?;
        let mut parser = ShellV2Parser::default();
        let mut result = crate::shell::ShellResult {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: None,
        };
        loop {
            let Some(data) = self.read(stream)? else {
                break;
            };
            parser.push(&data);
            let mut exit = false;
            while let Some(packet) = parser.next_packet()? {
                match packet {
                    ShellV2Packet::Stdout(chunk) => result.stdout.extend(chunk),
                    ShellV2Packet::Stderr(chunk) => result.stderr.extend(chunk),
                    ShellV2Packet::Exit(code) => {
                        result.exit_code = Some(i32::from(code));
                        exit = true;
                        break;
                    }
                    _ => {}
                }
            }
            if exit {
                break;
            }
        }
        self.close(stream)?;
        if result.exit_code.is_none() {
            return Err(AdbError::BadStatus(
                "shell stream closed without an exit code".to_owned(),
            ));
        }
        Ok(result)
    }

    /// Push bytes to `remote_path` through the `sync:` service (`SEND`/`DATA`/`DONE`).
    pub fn sync_send(
        &mut self,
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
        let stream = self.open("sync:")?;
        let spec = format!("{remote_path},{}", mode & 0o777);
        let mut header = Vec::with_capacity(8 + spec.len());
        header.extend_from_slice(b"SEND");
        header.extend_from_slice(&(spec.len() as u32).to_le_bytes());
        header.extend_from_slice(spec.as_bytes());
        self.write(stream, &header)?;

        for chunk in data.chunks(64 * 1024) {
            let mut packet = Vec::with_capacity(8 + chunk.len());
            packet.extend_from_slice(b"DATA");
            packet.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            packet.extend_from_slice(chunk);
            self.write(stream, &packet)?;
        }

        let mut done = [0u8; 8];
        done[..4].copy_from_slice(b"DONE");
        done[4..].copy_from_slice(&mtime.to_le_bytes());
        self.write(stream, &done)?;

        let response = self.read_exact(stream, 8)?;
        let result = match &response[..4] {
            b"OKAY" => Ok(()),
            b"FAIL" => {
                let len = (u32::from_le_bytes(response[4..].try_into().unwrap()) as usize)
                    .min(64 * 1024);
                let message = if len > 0 {
                    self.read_exact(stream, len)?
                } else {
                    Vec::new()
                };
                Err(AdbError::DeviceFail(
                    String::from_utf8_lossy(&message).into_owned(),
                ))
            }
            other => Err(AdbError::BadStatus(
                String::from_utf8_lossy(other).into_owned(),
            )),
        };
        self.close(stream)?;
        result
    }

    /// Read exactly `len` bytes from a stream without consuming anything beyond them.
    fn read_exact(&mut self, stream_id: u32, len: usize) -> Result<Vec<u8>, AdbError> {
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            {
                let state = self
                    .streams
                    .get_mut(&stream_id)
                    .ok_or_else(|| AdbError::BadStatus(format!("unknown stream {stream_id}")))?;
                if !state.incoming.is_empty() {
                    let take = (len - out.len()).min(state.incoming.len());
                    out.extend(state.incoming.drain(..take));
                    continue;
                }
                if state.closed {
                    return Err(AdbError::BadStatus(format!(
                        "stream {stream_id} closed after {} of {len} bytes",
                        out.len()
                    )));
                }
            }
            self.pump()?;
        }
        Ok(out)
    }
}

/// One decoded ADB shell protocol v2 packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellV2Packet {
    Stdin(Vec<u8>),
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exit(u8),
    CloseStdin,
    WindowSizeChange(Vec<u8>),
}

/// Incremental decoder for shell v2 packets (`id: u8 | len: u32 LE | payload`).
#[derive(Debug, Default)]
pub struct ShellV2Parser {
    buffer: Vec<u8>,
}

impl ShellV2Parser {
    pub fn push(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
    }

    /// Decode the next complete packet, if any.
    pub fn next_packet(&mut self) -> Result<Option<ShellV2Packet>, AdbError> {
        const HEADER: usize = 5;
        if self.buffer.len() < HEADER {
            return Ok(None);
        }
        let id = self.buffer[0];
        let len = u32::from_le_bytes(self.buffer[1..HEADER].try_into().unwrap()) as usize;
        if self.buffer.len() < HEADER + len {
            return Ok(None);
        }
        let payload = self.buffer[HEADER..HEADER + len].to_vec();
        self.buffer.drain(..HEADER + len);
        let packet = match id {
            SHELL_V2_STDIN => ShellV2Packet::Stdin(payload),
            SHELL_V2_STDOUT => ShellV2Packet::Stdout(payload),
            SHELL_V2_STDERR => ShellV2Packet::Stderr(payload),
            SHELL_V2_EXIT => ShellV2Packet::Exit(payload.first().copied().unwrap_or(0)),
            SHELL_V2_CLOSE_STDIN => ShellV2Packet::CloseStdin,
            SHELL_V2_WINDOW_SIZE_CHANGE => ShellV2Packet::WindowSizeChange(payload),
            other => {
                return Err(AdbError::BadStatus(format!(
                    "unknown shell v2 packet id {other}"
                )));
            }
        };
        Ok(Some(packet))
    }
}

/// State of one stream in a [`UsbAdbConnection`].
#[derive(Debug, Default)]
struct SharedStreamState {
    remote_id: Option<u32>,
    pending_acks: usize,
    incoming: VecDeque<u8>,
    closed: bool,
    error: Option<String>,
}

/// Streams and their wake-ups shared between the reader thread and the handles.
#[derive(Default)]
struct UsbSharedState {
    streams: Mutex<BTreeMap<u32, SharedStreamState>>,
    ready: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One open stream of a [`UsbAdbConnection`].
pub struct UsbStream<S: AdbUsbSender> {
    id: u32,
    max_payload: usize,
    sender: Arc<Mutex<S>>,
    shared: Arc<UsbSharedState>,
}

impl<S: AdbUsbSender> Clone for UsbStream<S> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            max_payload: self.max_payload,
            sender: Arc::clone(&self.sender),
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<S: AdbUsbSender> UsbStream<S> {
    /// Block until data arrives, or return `None` once the stream is closed and drained.
    pub fn read(&self) -> Result<Option<Vec<u8>>, AdbError> {
        let mut streams = lock(&self.shared.streams);
        loop {
            let Some(state) = streams.get_mut(&self.id) else {
                return Ok(None);
            };
            if !state.incoming.is_empty() {
                return Ok(Some(state.incoming.drain(..).collect()));
            }
            if let Some(error) = &state.error {
                return Err(AdbError::DeviceFail(error.clone()));
            }
            if state.closed {
                return Ok(None);
            }
            streams = self
                .shared
                .ready
                .wait(streams)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Write data in max-payload chunks, waiting for the device acknowledgement of each.
    pub fn write(&self, mut data: &[u8]) -> Result<(), AdbError> {
        while !data.is_empty() {
            let len = data.len().min(self.max_payload);
            let (chunk, rest) = data.split_at(len);
            data = rest;
            let remote_id = {
                let mut streams = lock(&self.shared.streams);
                loop {
                    let Some(state) = streams.get_mut(&self.id) else {
                        return Err(AdbError::BadStatus(format!("stream {} is closed", self.id)));
                    };
                    if let Some(error) = &state.error {
                        return Err(AdbError::DeviceFail(error.clone()));
                    }
                    if state.closed {
                        return Err(AdbError::BadStatus(format!(
                            "stream {} is closed",
                            self.id
                        )));
                    }
                    let remote_id = state.remote_id.ok_or_else(|| {
                        AdbError::BadStatus(format!("stream {} is not open", self.id))
                    })?;
                    if state.pending_acks == 0 {
                        state.pending_acks += 1;
                        break remote_id;
                    }
                    streams = self
                        .shared
                        .ready
                        .wait(streams)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            };
            let header = AdbUsbHeader::new(CMD_WRTE, self.id, remote_id, chunk);
            lock(&self.sender).send_packet(&header, chunk)?;
        }
        self.wait_acks()
    }

    fn wait_acks(&self) -> Result<(), AdbError> {
        let mut streams = lock(&self.shared.streams);
        loop {
            let Some(state) = streams.get(&self.id) else {
                return Ok(());
            };
            if let Some(error) = &state.error {
                return Err(AdbError::DeviceFail(error.clone()));
            }
            if state.pending_acks == 0 {
                return Ok(());
            }
            if state.closed {
                return Err(AdbError::BadStatus(format!(
                    "stream {} was closed while writing",
                    self.id
                )));
            }
            streams = self
                .shared
                .ready
                .wait(streams)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Close the stream, telling the device when its end is known.
    pub fn close(&self) -> Result<(), AdbError> {
        let state = lock(&self.shared.streams).remove(&self.id);
        self.shared.ready.notify_all();
        let Some(state) = state else {
            return Ok(());
        };
        if let Some(remote_id) = state.remote_id
            && !state.closed
        {
            let header = AdbUsbHeader::new(CMD_CLSE, self.id, remote_id, &[]);
            lock(&self.sender).send_packet(&header, &[])?;
        }
        Ok(())
    }
}

/// A local TCP port bridged to `localabstract` streams on the device.
#[derive(Debug)]
pub struct UsbForward {
    /// Bound local TCP port on `127.0.0.1`.
    pub port: u16,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl UsbForward {
    /// Stop accepting new bridged connections.
    pub fn stop(&self) {
        self.stop
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

impl Drop for UsbForward {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Concurrent ADB USB connection: a reader thread dispatches packets to
/// per-stream queues while a shared writer sends host packets.
pub struct UsbAdbConnection<S: AdbUsbSender + Send + 'static> {
    sender: Arc<Mutex<S>>,
    shared: Arc<UsbSharedState>,
    next_local_id: AtomicU32,
    max_payload: usize,
}

impl<S: AdbUsbSender + Send + 'static> UsbAdbConnection<S> {
    /// Start the reader thread on `receiver`; `sender` is shared by every stream.
    pub fn spawn(
        sender: S,
        receiver: impl AdbUsbReceiver + Send + 'static,
        max_payload: u32,
    ) -> Self {
        let sender = Arc::new(Mutex::new(sender));
        let shared = Arc::new(UsbSharedState::default());
        {
            let sender = Arc::clone(&sender);
            let shared = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("box-adb-usb-reader".into())
                .spawn(move || usb_reader_loop(receiver, sender, shared));
        }
        Self {
            sender,
            shared,
            next_local_id: AtomicU32::new(0),
            max_payload: (max_payload as usize).max(1),
        }
    }

    /// Open a service (e.g. `shell,v2,raw:cmd`, `localabstract:name`, `sync:`).
    pub fn open(&self, service: &str) -> Result<UsbStream<S>, AdbError> {
        let id = self.next_local_id.fetch_add(1, Ordering::Relaxed);
        lock(&self.shared.streams).insert(id, SharedStreamState::default());
        let mut payload = service.as_bytes().to_vec();
        payload.push(0);
        let header = AdbUsbHeader::new(CMD_OPEN, id, 0, &payload);
        if let Err(error) = lock(&self.sender).send_packet(&header, &payload) {
            lock(&self.shared.streams).remove(&id);
            return Err(error);
        }
        let stream = UsbStream {
            id,
            max_payload: self.max_payload,
            sender: Arc::clone(&self.sender),
            shared: Arc::clone(&self.shared),
        };
        stream.wait_open()?;
        Ok(stream)
    }

    /// Bind a local TCP port that bridges each connection to `localabstract:<name>`.
    pub fn forward(self: &Arc<Self>, name: &str) -> Result<UsbForward, AdbError> {
        self.forward_on(name, 0)
    }

    /// Like [`Self::forward`] on a specific local port (`0` = allocate one).
    pub fn forward_on(self: &Arc<Self>, name: &str, port: u16) -> Result<UsbForward, AdbError> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connection = Arc::clone(self);
        let service = format!("localabstract:{name}");
        let thread_stop = Arc::clone(&stop);
        let _ = std::thread::Builder::new()
            .name("box-adb-usb-forward".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((client, _)) => {
                            // Accepted sockets may inherit the listener's non-blocking flag (BSD).
                            let _ = client.set_nonblocking(false);
                            let connection = Arc::clone(&connection);
                            let service = service.clone();
                            let _ = std::thread::Builder::new()
                                .name("box-adb-usb-bridge".into())
                                .spawn(move || bridge_usb_stream(&connection, &service, client));
                        }
                        Err(ref error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                        Err(_) => break,
                    }
                }
            });
        Ok(UsbForward { port, stop })
    }
}

impl<S: AdbUsbSender> UsbStream<S> {
    fn wait_open(&self) -> Result<(), AdbError> {
        let mut streams = lock(&self.shared.streams);
        loop {
            let Some(state) = streams.get(&self.id) else {
                return Err(AdbError::BadStatus(format!(
                    "stream {} was closed",
                    self.id
                )));
            };
            if state.remote_id.is_some() {
                return Ok(());
            }
            if let Some(error) = &state.error {
                return Err(AdbError::DeviceFail(error.clone()));
            }
            if state.closed {
                return Err(AdbError::BadStatus(format!(
                    "stream {} was closed while opening",
                    self.id
                )));
            }
            streams = self
                .shared
                .ready
                .wait(streams)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

/// Dispatch incoming USB packets to their streams until the device goes away.
fn usb_reader_loop<S: AdbUsbSender>(
    mut receiver: impl AdbUsbReceiver,
    sender: Arc<Mutex<S>>,
    shared: Arc<UsbSharedState>,
) {
    loop {
        let (header, payload) = match receiver.recv_packet() {
            Ok(packet) => packet,
            Err(error) => {
                let mut streams = lock(&shared.streams);
                for state in streams.values_mut() {
                    state.closed = true;
                    state.error = Some(format!("USB connection lost: {error}"));
                }
                drop(streams);
                shared.ready.notify_all();
                return;
            }
        };
        let mut reply = None;
        {
            let mut streams = lock(&shared.streams);
            let local_id = header.arg1;
            match header.command {
                CMD_OKAY => {
                    if let Some(state) = streams.get_mut(&local_id) {
                        state.remote_id.get_or_insert(header.arg0);
                        state.pending_acks = state.pending_acks.saturating_sub(1);
                    }
                }
                CMD_WRTE => {
                    if let Some(state) = streams.get_mut(&local_id) {
                        state.remote_id.get_or_insert(header.arg0);
                        state.incoming.extend(payload);
                        reply = Some(AdbUsbHeader::new(CMD_OKAY, local_id, header.arg0, &[]));
                    }
                }
                CMD_CLSE => {
                    if let Some(state) = streams.get_mut(&local_id) {
                        state.closed = true;
                    }
                }
                CMD_OPEN => {
                    // Host-side connection never accepts device-initiated streams.
                    reply = Some(AdbUsbHeader::new(CMD_CLSE, header.arg1, header.arg0, &[]));
                }
                _ => {}
            }
        }
        shared.ready.notify_all();
        if let Some(header) = reply {
            let _ = lock(&sender).send_packet(&header, &[]);
        }
    }
}

/// Pump one TCP client to/from its `localabstract` stream until either side closes.
fn bridge_usb_stream<S: AdbUsbSender + Send + 'static>(
    connection: &UsbAdbConnection<S>,
    service: &str,
    client: std::net::TcpStream,
) {
    use std::io::{Read, Write};

    let stream = match connection.open(service) {
        Ok(stream) => stream,
        Err(_) => return,
    };
    let Ok(mut tcp_read) = client.try_clone() else {
        let _ = stream.close();
        return;
    };
    let Ok(mut tcp_write) = client.try_clone() else {
        let _ = stream.close();
        return;
    };
    let device_stream = stream.clone();
    let upstream = std::thread::spawn(move || {
        loop {
            match device_stream.read() {
                Ok(Some(data)) => {
                    if tcp_write.write_all(&data).is_err() {
                        break;
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        let _ = tcp_write.shutdown(std::net::Shutdown::Both);
    });

    let mut buf = [0u8; 16 * 1024];
    loop {
        match tcp_read.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if stream.write(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = stream.close();
    let _ = upstream.join();
}

/// USB bulk transfer buffer size used by [`NusbAdbTransport`].
#[cfg(feature = "direct-usb")]
const USB_TRANSFER_SIZE: usize = 64 * 1024;

/// ADB interface found on a USB device.
#[cfg(feature = "direct-usb")]
fn find_adb_interface(info: &nusb::DeviceInfo) -> Option<u8> {
    info.interfaces()
        .find(|interface| {
            interface.class() == ADB_USB_CLASS
                && interface.subclass() == ADB_USB_SUBCLASS
                && interface.protocol() == ADB_USB_PROTOCOL
        })
        .map(|interface| interface.interface_number())
}

/// nusb-backed [`AdbUsbTransport`]: claims the ADB interface and uses its bulk endpoints.
///
/// Stop the ADB server first: it holds the ADB USB interface exclusively.
#[cfg(feature = "direct-usb")]
pub struct NusbAdbTransport {
    /// Keeps the interface claimed for the lifetime of the transport.
    _interface: nusb::Interface,
    reader: nusb::io::EndpointRead<nusb::transfer::Bulk>,
    writer: nusb::io::EndpointWrite<nusb::transfer::Bulk>,
    serial: String,
}

#[cfg(feature = "direct-usb")]
impl NusbAdbTransport {
    /// Open the ADB USB interface of the selected device (or the only attached one).
    pub fn open(serial: Option<&str>) -> Result<Self, AdbError> {
        use nusb::MaybeFuture;

        let infos = nusb::list_devices()
            .wait()
            .map_err(|error| AdbError::BadStatus(format!("nusb list_devices failed: {error}")))?;
        let mut candidates = Vec::new();
        for info in infos {
            if let Some(serial) = serial
                && info.serial_number() != Some(serial)
            {
                continue;
            }
            if let Some(interface) = find_adb_interface(&info) {
                candidates.push((info, interface));
            }
        }
        let (info, interface) = match candidates.len() {
            0 => {
                return Err(AdbError::DeviceFail(
                    "no USB ADB device found (is USB debugging enabled?)".to_owned(),
                ));
            }
            1 => candidates.pop().unwrap(),
            count => {
                let serials: Vec<String> = candidates
                    .iter()
                    .filter_map(|(info, _)| info.serial_number().map(str::to_owned))
                    .collect();
                return Err(AdbError::DeviceFail(format!(
                    "multiple ({count}) USB ADB devices found: {}; select one with -s (--serial)",
                    serials.join(", ")
                )));
            }
        };
        let device = info
            .open()
            .wait()
            .map_err(|error| AdbError::DeviceFail(format!("open USB device: {error}")))?;
        let claimed = match device.claim_interface(interface).wait() {
            Ok(claimed) => claimed,
            Err(_) => device
                .detach_and_claim_interface(interface)
                .wait()
                .map_err(|error| {
                    AdbError::DeviceFail(format!("claim ADB USB interface: {error}"))
                })?,
        };
        let (ep_in, ep_out) = {
            use nusb::descriptors::TransferType;
            use nusb::transfer::Direction;

            let descriptor = claimed.descriptor().ok_or_else(|| {
                AdbError::DeviceFail("ADB interface descriptor unavailable".to_owned())
            })?;
            let mut ep_in = None;
            let mut ep_out = None;
            for endpoint in descriptor.endpoints() {
                if endpoint.transfer_type() != TransferType::Bulk {
                    continue;
                }
                match endpoint.direction() {
                    Direction::In => ep_in = Some(endpoint.address()),
                    Direction::Out => ep_out = Some(endpoint.address()),
                }
            }
            ep_in.zip(ep_out).ok_or_else(|| {
                AdbError::DeviceFail("ADB USB interface has no bulk IN/OUT endpoints".to_owned())
            })?
        };
        let ep_in = claimed
            .endpoint::<nusb::transfer::Bulk, nusb::transfer::In>(ep_in)
            .map_err(|error| AdbError::DeviceFail(format!("ADB bulk IN endpoint: {error}")))?;
        let ep_out = claimed
            .endpoint::<nusb::transfer::Bulk, nusb::transfer::Out>(ep_out)
            .map_err(|error| AdbError::DeviceFail(format!("ADB bulk OUT endpoint: {error}")))?;
        let reader = nusb::io::EndpointRead::new(ep_in, USB_TRANSFER_SIZE)
            .with_read_timeout(std::time::Duration::from_secs(15));
        let writer = nusb::io::EndpointWrite::new(ep_out, USB_TRANSFER_SIZE)
            .with_write_timeout(std::time::Duration::from_secs(15));
        Ok(Self {
            _interface: claimed,
            reader,
            writer,
            serial: info
                .serial_number()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{:04x}{:04x}", info.vendor_id(), info.product_id())),
        })
    }

    /// Serial number reported by the device (used by the in-process ADB server).
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// Split into the OUT half (keeps the interface claimed) and the IN half.
    pub fn split(self) -> (NusbAdbSender, NusbAdbReceiver) {
        (
            NusbAdbSender {
                _interface: self._interface,
                writer: self.writer,
            },
            NusbAdbReceiver {
                reader: self.reader,
            },
        )
    }
}

#[cfg(feature = "direct-usb")]
impl AdbUsbSender for NusbAdbTransport {
    fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError> {
        write_packet(&mut self.writer, header, payload)
    }
}

#[cfg(feature = "direct-usb")]
impl AdbUsbReceiver for NusbAdbTransport {
    fn recv_packet(&mut self) -> Result<(AdbUsbHeader, Vec<u8>), AdbError> {
        read_packet(&mut self.reader)
    }
}

/// OUT half of [`NusbAdbTransport`]; keeps the ADB interface claimed.
#[cfg(feature = "direct-usb")]
pub struct NusbAdbSender {
    _interface: nusb::Interface,
    writer: nusb::io::EndpointWrite<nusb::transfer::Bulk>,
}

#[cfg(feature = "direct-usb")]
impl AdbUsbSender for NusbAdbSender {
    fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError> {
        write_packet(&mut self.writer, header, payload)
    }
}

/// IN half of [`NusbAdbTransport`].
#[cfg(feature = "direct-usb")]
pub struct NusbAdbReceiver {
    reader: nusb::io::EndpointRead<nusb::transfer::Bulk>,
}

#[cfg(feature = "direct-usb")]
impl AdbUsbReceiver for NusbAdbReceiver {
    fn recv_packet(&mut self) -> Result<(AdbUsbHeader, Vec<u8>), AdbError> {
        read_packet(&mut self.reader)
    }
}

#[cfg(feature = "direct-usb")]
fn write_packet(
    writer: &mut nusb::io::EndpointWrite<nusb::transfer::Bulk>,
    header: &AdbUsbHeader,
    payload: &[u8],
) -> Result<(), AdbError> {
    use std::io::Write;

    let mut packet = Vec::with_capacity(USB_HEADER_LEN + payload.len());
    packet.extend_from_slice(&header.encode());
    packet.extend_from_slice(payload);
    writer.write_all(&packet)?;
    writer.flush()?;
    Ok(())
}

#[cfg(feature = "direct-usb")]
fn read_packet(
    reader: &mut nusb::io::EndpointRead<nusb::transfer::Bulk>,
) -> Result<(AdbUsbHeader, Vec<u8>), AdbError> {
    use std::io::Read;

    let mut raw = [0u8; USB_HEADER_LEN];
    reader.read_exact(&mut raw)?;
    let header = AdbUsbHeader::decode(&raw)?;
    let mut payload = vec![0u8; header.data_length as usize];
    if !payload.is_empty() {
        reader.read_exact(&mut payload)?;
    }
    Ok((header, payload))
}

/// Enumerate directly attached Android ADB devices over USB (bypassing ADB server `5037`).
#[cfg(feature = "direct-usb")]
pub fn list_usb_adb_devices() -> Result<Vec<UsbAdbDeviceInfo>, AdbError> {
    use nusb::MaybeFuture;

    let iter = nusb::list_devices()
        .wait()
        .map_err(|e| AdbError::BadStatus(format!("nusb list_devices failed: {e}")))?;
    let mut found = Vec::new();
    for dev in iter {
        let adb_iface = dev.interfaces().find(|i| {
            i.class() == ADB_USB_CLASS
                && i.subclass() == ADB_USB_SUBCLASS
                && i.protocol() == ADB_USB_PROTOCOL
        });
        if let Some(iface) = adb_iface {
            found.push(UsbAdbDeviceInfo {
                serial: dev.serial_number().map(str::to_owned),
                vendor_id: dev.vendor_id(),
                product_id: dev.product_id(),
                manufacturer: dev.manufacturer_string().map(str::to_owned),
                product: dev.product_string().map(str::to_owned),
                interface_number: iface.interface_number(),
            });
        }
    }
    Ok(found)
}

#[cfg(not(feature = "direct-usb"))]
pub fn list_usb_adb_devices() -> Result<Vec<UsbAdbDeviceInfo>, AdbError> {
    Err(AdbError::BadStatus(
        "built without `direct-usb` feature".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adb_usb_header_roundtrip_and_magic_validation() {
        let (hdr, payload) = build_cnxn_packet();
        assert_eq!(hdr.command, CMD_CNXN);
        assert_eq!(hdr.data_length as usize, payload.len());
        assert_eq!(hdr.data_crc32, payload_checksum(&payload));
        assert_eq!(hdr.magic, CMD_CNXN ^ 0xFFFF_FFFF);

        let encoded = hdr.encode();
        let decoded = AdbUsbHeader::decode(&encoded).unwrap();
        assert_eq!(decoded, hdr);

        let mut bad = encoded;
        bad[20] ^= 0xFF;
        assert!(AdbUsbHeader::decode(&bad).is_err());
    }

    #[test]
    fn list_usb_adb_devices_runs_without_panicking() {
        let res = list_usb_adb_devices();
        assert!(res.is_ok(), "nusb enumeration should succeed: {res:?}");
    }

    use std::collections::VecDeque;
    use std::thread;

    #[derive(Default)]
    struct MockTransport {
        incoming: VecDeque<(AdbUsbHeader, Vec<u8>)>,
        sent: Vec<(AdbUsbHeader, Vec<u8>)>,
    }

    impl MockTransport {
        fn with_incoming(packets: Vec<(AdbUsbHeader, Vec<u8>)>) -> Self {
            Self {
                incoming: packets.into(),
                sent: Vec::new(),
            }
        }
    }

    impl AdbUsbSender for MockTransport {
        fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError> {
            self.sent.push((header.clone(), payload.to_vec()));
            Ok(())
        }
    }

    impl AdbUsbReceiver for MockTransport {
        fn recv_packet(&mut self) -> Result<(AdbUsbHeader, Vec<u8>), AdbError> {
            self.incoming
                .pop_front()
                .ok_or_else(|| AdbError::BadStatus("no more mock packets".to_owned()))
        }
    }

    struct MockSigner {
        public_key: Option<Vec<u8>>,
    }

    impl AdbTokenSigner for MockSigner {
        fn sign_token(&self, token: &[u8]) -> Result<Vec<u8>, AdbError> {
            Ok(token.iter().rev().copied().collect())
        }

        fn public_key(&self) -> Option<Vec<u8>> {
            self.public_key.clone()
        }
    }

    fn auth_packet(kind: u32, payload: &[u8]) -> (AdbUsbHeader, Vec<u8>) {
        (
            AdbUsbHeader::new(CMD_AUTH, kind, 0, payload),
            payload.to_vec(),
        )
    }

    fn packet(command: u32, arg0: u32, arg1: u32, payload: &[u8]) -> (AdbUsbHeader, Vec<u8>) {
        (
            AdbUsbHeader::new(command, arg0, arg1, payload),
            payload.to_vec(),
        )
    }

    #[test]
    fn usb_adb_handshake_signs_the_token_and_connects() {
        let token = [7u8; 20];
        let device_banner = b"device::ro.product.name=redfin;ro.product.model=Pixel 5\0";
        let mut transport = MockTransport::with_incoming(vec![
            auth_packet(AUTH_TOKEN, &token),
            (
                AdbUsbHeader::new(
                    CMD_CNXN,
                    ADB_PROTOCOL_VERSION,
                    ADB_MAX_PAYLOAD,
                    device_banner,
                ),
                device_banner.to_vec(),
            ),
        ]);

        let outcome = perform_handshake(&mut transport, &MockSigner { public_key: None }).unwrap();
        assert!(matches!(
            outcome,
            HandshakeOutcome::Connected { version, max_payload, .. }
                if version == ADB_PROTOCOL_VERSION && max_payload == ADB_MAX_PAYLOAD
        ));

        assert_eq!(transport.sent.len(), 2);
        let (cnxn, banner) = &transport.sent[0];
        assert_eq!(cnxn.command, CMD_CNXN);
        assert_eq!(cnxn.arg0, ADB_PROTOCOL_VERSION);
        assert_eq!(banner.as_slice(), b"host::features=shell_v2,cmd,stat_v2\0");
        let (auth, signature) = &transport.sent[1];
        assert_eq!((auth.command, auth.arg0), (CMD_AUTH, AUTH_SIGNATURE));
        let expected: Vec<u8> = token.iter().rev().copied().collect();
        assert_eq!(signature, &expected);
    }

    #[test]
    fn usb_adb_handshake_sends_the_public_key_when_available() {
        let public_key = b"QAAAAMockPublicKey".to_vec();
        let mut transport = MockTransport::with_incoming(vec![
            auth_packet(AUTH_TOKEN, &[1u8; 20]),
            auth_packet(AUTH_RSAPUBLICKEY, &[]),
            (
                AdbUsbHeader::new(CMD_CNXN, ADB_PROTOCOL_VERSION, ADB_MAX_PAYLOAD, b"device::\0"),
                b"device::\0".to_vec(),
            ),
        ]);

        let outcome = perform_handshake(
            &mut transport,
            &MockSigner {
                public_key: Some(public_key.clone()),
            },
        )
        .unwrap();
        assert!(matches!(outcome, HandshakeOutcome::Connected { .. }));
        assert_eq!(transport.sent.len(), 3);
        let (auth, payload) = &transport.sent[2];
        assert_eq!((auth.command, auth.arg0), (CMD_AUTH, AUTH_RSAPUBLICKEY));
        let mut expected = public_key;
        expected.push(0);
        assert_eq!(payload, &expected);
    }

    #[test]
    fn usb_adb_handshake_reports_authorization_required_without_a_public_key() {
        let mut transport = MockTransport::with_incoming(vec![
            auth_packet(AUTH_TOKEN, &[2u8; 20]),
            auth_packet(AUTH_RSAPUBLICKEY, &[]),
        ]);
        let outcome = perform_handshake(&mut transport, &MockSigner { public_key: None });
        assert_eq!(outcome.unwrap(), HandshakeOutcome::AuthorizationRequired);
    }

    #[test]
    fn usb_adb_handshake_rejects_unexpected_packets() {
        let payload = b"unexpected";
        let mut transport = MockTransport::with_incoming(vec![(
            AdbUsbHeader::new(CMD_WRTE, 1, 2, payload),
            payload.to_vec(),
        )]);
        assert!(perform_handshake(&mut transport, &MockSigner { public_key: None }).is_err());
    }

    #[cfg(feature = "direct-usb")]
    const TEST_ADB_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIIEvwIBADANBgkqhkiG9w0BAQEFAASCBKkwggSlAgEAAoIBAQDkm4g1SkwxAQOg\n\
45CEG7d4brEGG61wmUbK3WNBfwQO9Z1JEmkw2tpQKn5QiNNb19rRegBIhGxs4609\n\
mgncxvuWvE58GyBpYOU1DS91uTBhfk7AkthtNM3FkZH4QmnF2vgohTXSf5zZON5X\n\
4w3S/fseG2IjTaaz87FgwoQSKtj+OVAipBFfG1foKIVZ2LUTTWdR2Poho+fhNFJf\n\
rzre2RK/ToPmVyhQs/R1FSiZVknjXZ5c2xVxXbKXHKBlN+TMt3GMcOYXKexpA1os\n\
dQ2TZKTNQD4BVl0ynMlsp+nlj7RsRDRkGr9+QTE1zOyMPivgHhTvx14J34XFg+NB\n\
toLIlBzdAgMBAAECggEBAKOuaNwfEmaT31E3HqY4YiksuDszXf+c/38I/KRMmU9M\n\
tQ04zXBZgq6bfk2TaiH8b4RE4icKCcf9THEq9ZzKLCFFOrzJf290HSjbA/w6WFW1\n\
5hUkDypCAINRMz6Z7rnnin8YweyxylAN08UBoUhM6Zwo5x933cBC3+Hz5DRN0YhT\n\
jnGL/4pKJpLtI1f+0rnxTYA6BhHYKwY+EMoEzG4SPfGacxVwT5rQ+ZHEmY/ZdVFR\n\
gDD3cLDCHOnQG/6WwQ9d2Vjal7PNmb1JdU5bu2e9aUVgtNCo93VyVWXbvbq8n5eM\n\
nzLE6wEzYHC/KnO/HXJCXUS/bcUwTz9WUaoToJo504ECgYEA9+TO8iMdwvBf5G3Y\n\
t3Ic9+PpiXI2bwAKwdY/0SM4L7VK8BkknfXRGKWvx8f/aG/0pU0lMqog4d69W4DY\n\
9TTvXYyANyCZ7WT7dXtwdiATt+7hMRP3etYWQwIT6hn//Mmg4mcxKHKIjTZHsXsD\n\
wIxoY88X0FwC78f5GTyOK/b9j7UCgYEA7BVF34AGIbIKXhLESpJZh7WljvQtnWAe\n\
rjF1wADmgCmAcSt5WU2BfAQhE8244RYlpGX6GBFadoczTwZa91QM5wfXGrtDelza\n\
VehgQiYrRqGbSl87GDpioiE/jFzBcCplC63ZTP2LojU/56rk0yarSP7V0P+NyEsR\n\
qy7Js7qYgYkCgYBlEIzqnTSCCHwf5kTnrYdv7SSGW+EjahH4qv/DpSdAFBqkPqv2\n\
FoUUFmDPA5P2oUZNqmETAdd8HtJ2ntZVSiqYqjKPxyPabEQ0xom4LyW65JI87xYD\n\
p4rV8N/rnoQGLLIB++5HvkI7yDh8fFmwQ84/euwLj6fG2HGPP2f7NqxzzQKBgQCB\n\
FZig/iVcIzdb/LLre14MwBuIMKcIV9gussiJdXSTOx4JwxWU6LYWE0Pqyh9+o1dt\n\
rnyy0DpAeOhrGzR9660qXbUV3rKko0SWmHqZcLlU42Q/pBZxxurLb5aJruXt6KBb\n\
ZHFekXvZ83e/ukdn1MrvHLfYkQL7M2Cz0t9isHJW0QKBgQDBrCqlpSHdrQV8pl5Q\n\
rbHd5D6xghKuEfU6N+MZv2gZ7oF6Cxz+XrrZ9ETcHwtGG+4M16mFCHkzb8BhYr1d\n\
cjjxjGcYa5z28PJjvXWWPnrq3fuP8wibxWoPDv+Pj3l8X2GOp/mKXirf9UfiZkF5\n\
0TZ5U+caaZVS/vCdmGe3a6RPcQ==\n\
-----END PRIVATE KEY-----\n";

    #[cfg(feature = "direct-usb")]
    #[test]
    fn rsa_adb_key_signer_produces_verifiable_signatures() {
        use rsa::pkcs1v15::{Signature, VerifyingKey};
        use rsa::pkcs8::DecodePrivateKey;
        use rsa::signature::Verifier;
        use sha1::Sha1;

        let signer = RsaAdbKeySigner::from_pkcs8_pem(TEST_ADB_KEY_PEM).unwrap();
        let token = [9u8; 20];
        let signature = signer.sign_token(&token).unwrap();
        assert_eq!(signature.len(), 256);

        let private = rsa::RsaPrivateKey::from_pkcs8_pem(TEST_ADB_KEY_PEM).unwrap();
        let verifying = VerifyingKey::<Sha1>::new(private.to_public_key());
        let signature = Signature::try_from(signature.as_slice()).unwrap();
        verifying.verify(&token, &signature).unwrap();
    }

    #[test]
    fn usb_mux_opens_a_stream_exchanges_data_and_closes() {
        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 100, 0, &[]),
            packet(CMD_WRTE, 100, 0, b"hello"),
            packet(CMD_OKAY, 100, 0, &[]),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        let stream = mux.open("shell,v2,raw:echo hi").unwrap();
        assert_eq!(stream, 0);
        assert_eq!(mux.read(stream).unwrap(), Some(b"hello".to_vec()));
        mux.write(stream, b"world").unwrap();
        mux.close(stream).unwrap();

        assert_eq!(
            mux.transport().sent,
            vec![
                packet(CMD_OPEN, 0, 0, b"shell,v2,raw:echo hi\0"),
                packet(CMD_OKAY, 0, 100, &[]),
                packet(CMD_WRTE, 0, 100, b"world"),
                packet(CMD_CLSE, 0, 100, &[]),
            ]
        );
    }

    #[test]
    fn usb_mux_chunks_writes_to_the_max_payload() {
        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 7, 0, &[]),
            packet(CMD_OKAY, 7, 0, &[]),
            packet(CMD_OKAY, 7, 0, &[]),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 3);
        let stream = mux.open("shell:true").unwrap();
        mux.write(stream, b"abcdef").unwrap();

        let writes: Vec<Vec<u8>> = mux
            .transport()
            .sent
            .iter()
            .filter(|(header, _)| header.command == CMD_WRTE)
            .map(|(_, payload)| payload.clone())
            .collect();
        assert_eq!(writes, vec![b"abc".to_vec(), b"def".to_vec()]);
    }

    #[test]
    fn usb_mux_refuses_device_initiated_streams() {
        let mut transport = MockTransport::with_incoming(vec![packet(CMD_OPEN, 5, 0, b"shell:x\0")]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        mux.pump().unwrap();
        assert_eq!(mux.transport().sent, vec![packet(CMD_CLSE, 0, 5, &[])]);
    }

    #[test]
    fn usb_mux_reports_closed_streams_while_opening() {
        let mut transport = MockTransport::with_incoming(vec![packet(CMD_CLSE, 0, 0, &[])]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        let error = mux.open("shell,v2,raw:false").unwrap_err();
        assert!(error.to_string().contains("closed"), "{error}");
    }

    fn shell_packet(id: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![id];
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn usb_mux_shell_parses_stdout_stderr_and_exit() {
        let mut output = shell_packet(SHELL_V2_STDOUT, b"hi\n");
        output.extend(shell_packet(SHELL_V2_STDERR, b"oops\n"));
        output.extend(shell_packet(SHELL_V2_EXIT, &[3]));

        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 9, 0, &[]),
            packet(CMD_WRTE, 9, 0, &output),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        let result = mux.shell("echo hi").unwrap();
        assert_eq!(result.stdout, b"hi\n");
        assert_eq!(result.stderr, b"oops\n");
        assert_eq!(result.exit_code, Some(3));

        // The shell v2 raw service is requested and the stream is closed afterwards.
        assert_eq!(
            mux.transport().sent[0],
            packet(CMD_OPEN, 0, 0, b"shell,v2,raw:echo hi\0")
        );
        assert!(
            mux.transport()
                .sent
                .iter()
                .any(|(header, _)| header.command == CMD_CLSE)
        );
    }

    #[test]
    fn usb_mux_shell_reassembles_split_packets() {
        let exit = shell_packet(SHELL_V2_EXIT, &[0]);
        let (first, second) = exit.split_at(3);
        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 4, 0, &[]),
            packet(CMD_WRTE, 4, 0, first),
            packet(CMD_WRTE, 4, 0, second),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        let result = mux.shell("true").unwrap();
        assert_eq!(result.exit_code, Some(0));
        assert!(result.stdout.is_empty());
        assert!(result.stderr.is_empty());
    }

    #[test]
    fn usb_mux_shell_reports_a_stream_closed_without_exit() {
        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 3, 0, &[]),
            packet(CMD_CLSE, 3, 0, &[]),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        let error = mux.shell("false").unwrap_err();
        assert!(error.to_string().contains("exit"), "{error}");
    }

    #[test]
    fn usb_mux_shell_rejects_unknown_packet_ids() {
        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 2, 0, &[]),
            packet(CMD_WRTE, 2, 0, &shell_packet(9, b"x")),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        assert!(mux.shell("x").is_err());
    }

    #[test]
    fn usb_mux_sync_push_streams_data_and_reports_okay() {
        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 11, 0, &[]),
            packet(CMD_OKAY, 11, 0, &[]),
            packet(CMD_OKAY, 11, 0, &[]),
            packet(CMD_OKAY, 11, 0, &[]),
            packet(CMD_WRTE, 11, 0, b"OKAY\0\0\0\0"),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        mux.sync_send("/data/local/tmp/x.dex", 0o644, 1_700_000_000, b"payload")
            .unwrap();

        assert_eq!(mux.transport().sent[0], packet(CMD_OPEN, 0, 0, b"sync:\0"));
        let writes: Vec<Vec<u8>> = mux
            .transport()
            .sent
            .iter()
            .filter(|(header, _)| header.command == CMD_WRTE)
            .map(|(_, payload)| payload.clone())
            .collect();
        assert_eq!(writes.len(), 3);
        assert_eq!(&writes[0][..4], b"SEND");
        assert!(writes[0].ends_with(b"/data/local/tmp/x.dex,420"), "{writes:?}");
        assert_eq!(&writes[1][..4], b"DATA");
        assert_eq!(&writes[1][8..], b"payload");
        assert_eq!(&writes[2][..4], b"DONE");
        assert!(
            mux.transport()
                .sent
                .iter()
                .any(|(header, _)| header.command == CMD_CLSE)
        );
    }

    #[test]
    fn usb_mux_sync_push_surfaces_device_failures() {
        let mut response = b"FAIL".to_vec();
        response.extend_from_slice(&5u32.to_le_bytes());
        response.extend_from_slice(b"error");
        let mut transport = MockTransport::with_incoming(vec![
            packet(CMD_OKAY, 12, 0, &[]),
            packet(CMD_OKAY, 12, 0, &[]),
            packet(CMD_OKAY, 12, 0, &[]),
            packet(CMD_OKAY, 12, 0, &[]),
            packet(CMD_WRTE, 12, 0, &response),
        ]);
        let mut mux = AdbUsbMux::new(&mut transport, 4096);
        let error = mux
            .sync_send("/data/local/tmp/x.dex", 0o644, 0, b"payload")
            .unwrap_err();
        assert!(error.to_string().contains("error"), "{error}");
    }

    use std::sync::mpsc;

    /// Sender half backed by a channel: packets written by the host.
    struct ChannelSender {
        sent: mpsc::Sender<(AdbUsbHeader, Vec<u8>)>,
    }

    impl AdbUsbSender for ChannelSender {
        fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError> {
            self.sent
                .send((header.clone(), payload.to_vec()))
                .map_err(|_| AdbError::BadStatus("sent channel closed".to_owned()))
        }
    }

    /// Receiver half backed by a channel: packets "from the device".
    struct ChannelReceiver {
        incoming: mpsc::Receiver<(AdbUsbHeader, Vec<u8>)>,
    }

    impl AdbUsbReceiver for ChannelReceiver {
        fn recv_packet(&mut self) -> Result<(AdbUsbHeader, Vec<u8>), AdbError> {
            self.incoming
                .recv()
                .map_err(|_| AdbError::BadStatus("incoming channel closed".to_owned()))
        }
    }

    #[test]
    fn usb_connection_forwards_tcp_to_localabstract() {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        use std::sync::Arc;
        use std::time::Duration;

        let (to_host, to_host_rx) = mpsc::channel();
        let (from_host, from_host_rx) = mpsc::channel();
        let connection = UsbAdbConnection::spawn(
            ChannelSender { sent: from_host },
            ChannelReceiver { incoming: to_host_rx },
            ADB_MAX_PAYLOAD,
        );
        let forward = Arc::new(connection).forward("box_adb_test").unwrap();

        let device = thread::spawn(move || {
            let timeout = Duration::from_secs(10);
            // Accept the bridged stream.
            let (open, payload) = from_host_rx.recv_timeout(timeout).unwrap();
            assert_eq!((open.command, open.arg0, open.arg1), (CMD_OPEN, 0, 0));
            assert_eq!(payload, b"localabstract:box_adb_test\0");
            to_host.send(packet(CMD_OKAY, 100, 0, &[])).unwrap();

            // Device data reaches the TCP client.
            to_host.send(packet(CMD_WRTE, 100, 0, b"hello")).unwrap();
            let (ack, _) = from_host_rx.recv_timeout(timeout).unwrap();
            assert_eq!((ack.command, ack.arg0, ack.arg1), (CMD_OKAY, 0, 100));

            // TCP data reaches the device as WRTE, then it is acknowledged.
            let (write, payload) = from_host_rx.recv_timeout(timeout).unwrap();
            assert_eq!((write.command, write.arg0, write.arg1), (CMD_WRTE, 0, 100));
            assert_eq!(payload, b"ping");
            to_host.send(packet(CMD_OKAY, 100, 0, &[])).unwrap();

            // Closing the TCP client closes the stream.
            let (close, _) = from_host_rx.recv_timeout(timeout).unwrap();
            assert_eq!((close.command, close.arg0), (CMD_CLSE, 0));
        });

        let mut client = TcpStream::connect(("127.0.0.1", forward.port)).unwrap();
        let mut hello = [0u8; 5];
        client.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, b"hello");
        client.write_all(b"ping").unwrap();
        drop(client);
        device.join().unwrap();
    }

    #[test]
    fn usb_connection_reports_disconnects_to_open_streams() {
        use std::sync::Arc;
        use std::time::Duration;

        let (to_host, to_host_rx) = mpsc::channel();
        let (from_host, from_host_rx) = mpsc::channel();
        let connection = Arc::new(UsbAdbConnection::spawn(
            ChannelSender { sent: from_host },
            ChannelReceiver { incoming: to_host_rx },
            ADB_MAX_PAYLOAD,
        ));

        let opener = {
            let connection = Arc::clone(&connection);
            thread::spawn(move || connection.open("localabstract:box_adb_test"))
        };
        let (open, _) = from_host_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(open.command, CMD_OPEN);
        to_host.send(packet(CMD_OKAY, 100, 0, &[])).unwrap();
        let stream = opener.join().unwrap().unwrap();

        // Losing the USB device wakes readers with an error.
        drop(to_host);
        let error = stream.read().unwrap_err();
        assert!(error.to_string().contains("connection lost"), "{error}");
    }
}
