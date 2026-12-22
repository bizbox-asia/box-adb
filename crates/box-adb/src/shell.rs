//! Shell execution and structured shell results.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::thread;

use crate::client::AdbClient;
use crate::error::AdbError;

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

/// Options for [`AdbClient::shell_v2_with_options`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellOptions {
    /// Request a remote PTY (`pty`) instead of raw I/O (`raw`).
    pub pty: bool,
    /// Value for the `TERM=` service argument (adb sends `dumb` when unset).
    pub term: Option<String>,
    /// Close the remote stdin immediately instead of forwarding local stdin.
    pub close_stdin: bool,
}

impl ShellOptions {
    fn service(&self, cmd: &str) -> String {
        let mut service = String::from("shell,v2");
        if let Some(term) = &self.term {
            service.push_str(",TERM=");
            service.push_str(term);
        }
        service.push_str(if self.pty { ",pty:" } else { ",raw:" });
        service.push_str(cmd);
        service
    }
}

/// Write one `shell,v2` protocol packet (id + little-endian length + payload).
fn write_shell_packet(stream: &mut impl Write, id: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > u32::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "packet too large",
        ));
    }
    stream.write_all(&[id])?;
    stream.write_all(&(payload.len() as u32).to_le_bytes())?;
    stream.write_all(payload)
}

impl AdbClient {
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

    /// Stream a command through `shell,v2` with PTY control.
    ///
    /// Unlike [`Self::shell_v2`], output is written as it arrives and local
    /// `stdin` can be forwarded (or closed with [`ShellOptions::close_stdin`])
    /// using the shell protocol's stdin packets. Returns the remote exit code.
    pub fn shell_v2_with_options(
        &self,
        serial: &str,
        cmd: &str,
        options: &ShellOptions,
        stdin: Option<Box<dyn Read + Send>>,
        stdout: &mut dyn Write,
        stderr: &mut dyn Write,
    ) -> Result<Option<i32>, AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, &options.service(cmd))?;

        match stdin {
            Some(stdin) if !options.close_stdin => {
                let mut writer = stream.try_clone()?;
                thread::spawn(move || {
                    let mut stdin = stdin;
                    let mut buf = [0u8; 8192];
                    loop {
                        match stdin.read(&mut buf) {
                            Ok(0) => {
                                let _ = write_shell_packet(&mut writer, 4, &[]);
                                break;
                            }
                            Ok(n) => {
                                if write_shell_packet(&mut writer, 0, &buf[..n]).is_err() {
                                    break;
                                }
                            }
                            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    }
                    let _ = writer.shutdown(Shutdown::Write);
                });
            }
            _ if options.close_stdin => {
                write_shell_packet(&mut stream, 4, &[])?;
            }
            _ => {}
        }

        let mut exit_code = None;
        loop {
            let mut hdr = [0u8; 5];
            match stream.read_exact(&mut hdr) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(AdbError::Io(e)),
            }
            let len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
            if len > 16 * 1024 * 1024 {
                return Err(AdbError::PayloadTooLarge(len));
            }
            let mut payload = vec![0u8; len];
            if len > 0 {
                stream.read_exact(&mut payload)?;
            }
            match hdr[0] {
                1 => {
                    stdout.write_all(&payload)?;
                    stdout.flush()?;
                }
                2 => {
                    stderr.write_all(&payload)?;
                    stderr.flush()?;
                }
                3 => {
                    exit_code = payload.first().map(|&code| i32::from(code));
                    break;
                }
                _ => {}
            }
        }
        Ok(exit_code)
    }

    /// Stream `exec:<cmd>` output without any line-ending translation.
    pub fn exec_out_stream(
        &self,
        serial: &str,
        cmd: &str,
        out: &mut dyn Write,
    ) -> Result<(), AdbError> {
        let mut stream = self.open_transport(serial)?;
        Self::send_cmd(&mut stream, &format!("exec:{cmd}"))?;
        io::copy(&mut stream, out)?;
        out.flush()?;
        Ok(())
    }
}
