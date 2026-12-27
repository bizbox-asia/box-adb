//! Pure-Rust Direct USB ADB transport (`--direct-usb`) powered by `nusb` (zero `libusb` C dep).
//!
//! Discovers Android devices exposing the standard ADB USB interface
//! (`class=0xFF, subclass=0x42, protocol=0x01`) directly over USB without talking to the
//! Platform Tools ADB server (`127.0.0.1:5037`), and implements the 24-byte ADB USB packet layer.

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

/// Bidirectional ADB USB packet endpoint (the bulk endpoints of the ADB interface).
pub trait AdbUsbTransport {
    /// Send one 24-byte ADB USB header followed by its payload.
    fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError>;
    /// Receive one ADB USB packet (header + payload).
    fn recv_packet(&mut self) -> Result<(AdbUsbHeader, Vec<u8>), AdbError>;
}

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

    impl AdbUsbTransport for MockTransport {
        fn send_packet(&mut self, header: &AdbUsbHeader, payload: &[u8]) -> Result<(), AdbError> {
            self.sent.push((header.clone(), payload.to_vec()));
            Ok(())
        }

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
}
