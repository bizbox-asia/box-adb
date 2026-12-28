//! In-process ADB server backed by a direct USB ADB connection.
//!
//! Speaks the subset of the ADB host protocol used by [`crate::AdbClient`], so
//! `box-mirror --direct-usb` can run without the Platform Tools ADB server.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use crate::AdbError;
use crate::transport::{encode_frame, parse_hex_len};
use crate::usb::{AdbUsbSender, UsbAdbConnection, UsbForward, UsbStream};

/// One active local port forward.
struct ForwardEntry {
    remote: String,
    _handle: UsbForward,
}

struct ServerShared<S: AdbUsbSender + Send + 'static> {
    connection: Arc<UsbAdbConnection<S>>,
    serial: String,
    forwards: Mutex<BTreeMap<u16, ForwardEntry>>,
}

/// A local ADB server (`127.0.0.1`) backed by a direct USB ADB connection.
pub struct UsbAdbServer {
    addr: SocketAddr,
}

impl UsbAdbServer {
    /// Open the USB device, authenticate with the host ADB key, and serve the
    /// ADB host protocol. Stop the ADB server first: it holds the USB interface.
    #[cfg(feature = "direct-usb")]
    pub fn start(serial: Option<&str>) -> Result<Self, AdbError> {
        use crate::usb::{HandshakeOutcome, NusbAdbTransport, RsaAdbKeySigner, perform_handshake};

        let mut transport = NusbAdbTransport::open(serial)?;
        let serial = transport.serial().to_owned();
        let home = std::env::var_os("HOME")
            .ok_or_else(|| AdbError::Config("HOME is not set".to_owned()))?;
        let key_path = std::path::PathBuf::from(home).join(".android").join("adbkey");
        let signer = RsaAdbKeySigner::from_file(&key_path)?;
        match perform_handshake(&mut transport, &signer)? {
            HandshakeOutcome::Connected { max_payload, .. } => {
                let (sender, receiver) = transport.split();
                let connection = UsbAdbConnection::spawn(sender, receiver, max_payload);
                Self::serve(connection, serial)
            }
            HandshakeOutcome::AuthorizationRequired => Err(AdbError::DeviceFail(
                "device is not authorized for this ADB key; accept the USB debugging prompt (or run adb once)"
                    .to_owned(),
            )),
        }
    }

    /// Serve the host protocol for an existing USB connection.
    pub fn serve<S: AdbUsbSender + Send + 'static>(
        connection: UsbAdbConnection<S>,
        serial: String,
    ) -> Result<Self, AdbError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(ServerShared {
            connection: Arc::new(connection),
            serial,
            forwards: Mutex::new(BTreeMap::new()),
        });
        std::thread::Builder::new()
            .name("box-adb-usb-server".into())
            .spawn(move || {
                for client in listener.incoming().flatten() {
                    let shared = Arc::clone(&shared);
                    let _ = std::thread::Builder::new()
                        .name("box-adb-usb-client".into())
                        .spawn(move || {
                            let _ = handle_client(shared, client);
                        });
                }
            })
            .map_err(AdbError::Io)?;
        Ok(Self { addr })
    }

    /// Address the ADB server listens on.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

/// Serve one ADB client connection (host services, then one device service).
fn handle_client<S: AdbUsbSender + Send + 'static>(
    shared: Arc<ServerShared<S>>,
    mut client: TcpStream,
) -> Result<(), AdbError> {
    let _ = client.set_nodelay(true);
    loop {
        let request = read_request(&mut client)?;
        if request == "host:devices" || request == "host:devices-l" {
            let line = format!(
                "{}\tdevice usb:1-1 product:box model:box device:box transport_id:1\n",
                shared.serial
            );
            reply(&mut client, &line)?;
        } else if request == "host:version" {
            reply(&mut client, "0029")?;
        } else if request == "host:list-forward" {
            let forwards = shared
                .forwards
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut text = String::new();
            for (port, entry) in forwards.iter() {
                text.push_str(&format!("{}\ttcp:{}\t{}\n", shared.serial, port, entry.remote));
            }
            drop(forwards);
            reply(&mut client, &text)?;
        } else if let Some(serial) = request.strip_prefix("host:transport:") {
            if serial != shared.serial {
                fail(&mut client, &format!("device '{serial}' not found"))?;
                continue;
            }
            client.write_all(b"OKAY")?;
            return serve_device(&shared, client);
        } else if let Some(rest) = request.strip_prefix("host-serial:") {
            let Some((serial, service)) = rest.split_once(':') else {
                fail(&mut client, "invalid host-serial request")?;
                continue;
            };
            if serial != shared.serial {
                fail(&mut client, &format!("device '{serial}' not found"))?;
                continue;
            }
            if let Some(spec) = service.strip_prefix("forward:") {
                handle_forward(&shared, &mut client, spec)?;
            } else if let Some(local) = service.strip_prefix("killforward:") {
                let port = local
                    .strip_prefix("tcp:")
                    .and_then(|port| port.parse::<u16>().ok());
                if let Some(port) = port {
                    shared
                        .forwards
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&port);
                }
                client.write_all(b"OKAY")?;
            } else {
                fail(&mut client, &format!("unsupported host service: {service}"))?;
            }
        } else {
            fail(&mut client, &format!("unsupported request: {request}"))?;
        }
    }
}

/// Create a local TCP forward to a device `localabstract` socket.
fn handle_forward<S: AdbUsbSender + Send + 'static>(
    shared: &ServerShared<S>,
    client: &mut TcpStream,
    spec: &str,
) -> Result<(), AdbError> {
    let spec = spec.strip_prefix("norebind:").unwrap_or(spec);
    let Some((local, remote)) = spec.split_once(';') else {
        return fail(client, "invalid forward specification");
    };
    let Some(port) = local
        .strip_prefix("tcp:")
        .and_then(|port| port.parse::<u16>().ok())
    else {
        return fail(client, "only tcp forwards are supported");
    };
    let Some(name) = remote.strip_prefix("localabstract:") else {
        return fail(client, "only localabstract forwards are supported");
    };
    match shared.connection.forward_on(name, port) {
        Ok(handle) => {
            let assigned = handle.port;
            shared
                .forwards
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    assigned,
                    ForwardEntry {
                        remote: remote.to_owned(),
                        _handle: handle,
                    },
                );
            // adb acknowledges the request, then the forward itself; for
            // tcp:0 the allocated port follows the second OKAY.
            client.write_all(b"OKAY")?;
            client.write_all(b"OKAY")?;
            if port == 0 {
                client.write_all(&encode_frame(&assigned.to_string())?)?;
            }
            Ok(())
        }
        Err(error) => fail(client, &error.to_string()),
    }
}

/// After `host:transport`, run one device service over a USB stream.
fn serve_device<S: AdbUsbSender + Send + 'static>(
    shared: &ServerShared<S>,
    mut client: TcpStream,
) -> Result<(), AdbError> {
    loop {
        let service = read_request(&mut client)?;
        if service.starts_with("host:") {
            fail(
                &mut client,
                &format!("unsupported request in device mode: {service}"),
            )?;
            continue;
        }
        match shared.connection.open(&service) {
            Ok(stream) => {
                client.write_all(b"OKAY")?;
                return pump_stream(stream, client);
            }
            Err(error) => fail(&mut client, &error.to_string())?,
        }
    }
}

/// Bridge one USB stream to its ADB client socket until either side closes.
fn pump_stream<S: AdbUsbSender + Send + 'static>(
    stream: UsbStream<S>,
    client: TcpStream,
) -> Result<(), AdbError> {
    let Ok(mut tcp_read) = client.try_clone() else {
        let _ = stream.close();
        return Ok(());
    };
    let mut tcp_write = client;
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
    Ok(())
}

fn read_request(stream: &mut TcpStream) -> Result<String, AdbError> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header)?;
    let len = parse_hex_len(header)?;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|_| AdbError::InvalidUtf8)
}

fn reply(stream: &mut TcpStream, text: &str) -> Result<(), AdbError> {
    stream.write_all(b"OKAY")?;
    stream.write_all(&encode_frame(text)?)?;
    Ok(())
}

fn fail(stream: &mut TcpStream, message: &str) -> Result<(), AdbError> {
    stream.write_all(b"FAIL")?;
    stream.write_all(&encode_frame(message)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::{
        ADB_MAX_PAYLOAD, AdbUsbHeader, AdbUsbReceiver, AdbUsbSender, CMD_CLSE, CMD_OKAY, CMD_OPEN,
        CMD_WRTE,
    };
    use crate::AdbClient;
    use std::sync::mpsc;
    use std::time::Duration;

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

    fn serve_test_server() -> (
        UsbAdbServer,
        mpsc::Sender<(AdbUsbHeader, Vec<u8>)>,
        mpsc::Receiver<(AdbUsbHeader, Vec<u8>)>,
    ) {
        let (to_host, to_host_rx) = mpsc::channel();
        let (from_host, from_host_rx) = mpsc::channel();
        let connection = UsbAdbConnection::spawn(
            ChannelSender { sent: from_host },
            ChannelReceiver { incoming: to_host_rx },
            ADB_MAX_PAYLOAD,
        );
        let server = UsbAdbServer::serve(connection, "08101FDD4000BP".to_owned()).unwrap();
        (server, to_host, from_host_rx)
    }

    fn packet(command: u32, arg0: u32, arg1: u32, payload: &[u8]) -> (AdbUsbHeader, Vec<u8>) {
        (AdbUsbHeader::new(command, arg0, arg1, payload), payload.to_vec())
    }

    #[test]
    fn usb_server_lists_the_attached_device() {
        let (server, _to_host, _from_host) = serve_test_server();
        let client = AdbClient::new(server.addr()).unwrap();
        let devices = client.list_devices().unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].serial, "08101FDD4000BP");
        assert_eq!(devices[0].transport, "usb");
    }

    #[test]
    fn usb_server_runs_shell_commands_over_the_usb_stream() {
        let (server, to_host, from_host) = serve_test_server();
        let client = AdbClient::new(server.addr()).unwrap();
        let device = std::thread::spawn(move || {
            let timeout = Duration::from_secs(10);
            let (open, payload) = from_host.recv_timeout(timeout).unwrap();
            assert_eq!(open.command, CMD_OPEN);
            assert_eq!(payload, b"shell,v2,raw:echo hello\0");
            to_host.send(packet(CMD_OKAY, 60, 0, &[])).unwrap();

            let mut output = vec![1u8];
            output.extend_from_slice(&6u32.to_le_bytes());
            output.extend_from_slice(b"hello\n");
            output.push(3);
            output.extend_from_slice(&1u32.to_le_bytes());
            output.push(0);
            to_host.send(packet(CMD_WRTE, 60, 0, &output)).unwrap();
            let (ack, _) = from_host.recv_timeout(timeout).unwrap();
            assert_eq!(ack.command, CMD_OKAY);
        });

        let result = client.shell_v2("08101FDD4000BP", "echo hello").unwrap();
        assert_eq!(result.stdout_lossy(), "hello\n");
        assert_eq!(result.exit_code, Some(0));
        device.join().unwrap();
    }

    #[test]
    fn usb_server_forwards_local_ports_to_localabstract() {
        use std::io::Read;
        use std::net::TcpStream;

        let (server, to_host, from_host) = serve_test_server();
        let client = AdbClient::new(server.addr()).unwrap();
        let lease = client
            .acquire_fresh_forward("08101FDD4000BP", "localabstract:box_adb_test")
            .unwrap();

        let device = std::thread::spawn(move || {
            let timeout = Duration::from_secs(10);
            let (open, payload) = from_host.recv_timeout(timeout).unwrap();
            assert_eq!(open.command, CMD_OPEN);
            assert_eq!(payload, b"localabstract:box_adb_test\0");
            to_host.send(packet(CMD_OKAY, 70, 0, &[])).unwrap();
            to_host.send(packet(CMD_WRTE, 70, 0, b"hi")).unwrap();
            let (ack, _) = from_host.recv_timeout(timeout).unwrap();
            assert_eq!(ack.command, CMD_OKAY);
            let (close, _) = from_host.recv_timeout(timeout).unwrap();
            assert_eq!(close.command, CMD_CLSE);
        });

        let mut tcp = TcpStream::connect(lease.addr()).unwrap();
        let mut hi = [0u8; 2];
        tcp.read_exact(&mut hi).unwrap();
        assert_eq!(&hi, b"hi");
        drop(tcp);
        drop(lease);
        device.join().unwrap();
    }
}
