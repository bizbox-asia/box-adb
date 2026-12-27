//! Deployment for the Android payload bundled into a release executable.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use box_adb::{AdbClient, ForwardLease};

use crate::RemoteClient;

const BACKUP_DEX: &str = "/data/local/tmp/box-adb-rollback.dex";
const BACKUP_SO: &str = "/data/local/tmp/box-adb-rollback.so";

pub struct AgentBundle {
    pub id: &'static str,
    dex: &'static [u8],
    native: &'static [u8],
    native_x86_64: Option<&'static [u8]>,
}

#[cfg(box_embedded_agent)]
const EMBEDDED_X86_64: Option<&'static [u8]> = {
    #[cfg(box_embedded_agent_x86_64)]
    {
        Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/libbox_agent_x86_64.so"
        )))
    }
    #[cfg(not(box_embedded_agent_x86_64))]
    {
        None
    }
};

#[cfg(box_embedded_agent)]
static EMBEDDED: AgentBundle = AgentBundle {
    id: env!("BOX_ADB_EMBEDDED_ID"),
    dex: include_bytes!(concat!(env!("OUT_DIR"), "/classes.dex")),
    native: include_bytes!(concat!(env!("OUT_DIR"), "/libbox_agent.so")),
    native_x86_64: EMBEDDED_X86_64,
};

pub fn embedded() -> Option<&'static AgentBundle> {
    #[cfg(box_embedded_agent)]
    return Some(&EMBEDDED);
    #[cfg(not(box_embedded_agent))]
    return None;
}

fn next_suffix() -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{:x}_{nanos:x}_{sequence:x}", std::process::id())
}

impl AgentBundle {
    fn control_socket(&self) -> String {
        format!("box_adb_{}_ctrl", self.id)
    }

    fn deploy(&self, adb: &AdbClient, serial: &str) -> Result<(String, String), String> {
        let prefix = format!("/data/local/tmp/box-adb-{}", self.id);
        let dex = format!("{prefix}.dex");
        let native = format!("{prefix}.so");
        Self::install_file(adb, serial, &dex, self.dex, 0o644)?;
        Self::install_file(
            adb,
            serial,
            &native,
            self.native_for(adb, serial),
            0o755,
        )?;
        Ok((dex, native))
    }

    /// Pick the embedded native library for the device ABI: x86_64 emulator
    /// images cannot load the ARM64 build.
    fn native_for(&self, adb: &AdbClient, serial: &str) -> &'static [u8] {
        if let Some(x86_64) = self.native_x86_64
            && adb
                .shell(serial, "getprop ro.product.cpu.abi")
                .is_ok_and(|abi| abi.trim() == "x86_64")
        {
            return x86_64;
        }
        self.native
    }

    fn install_file(
        adb: &AdbClient,
        serial: &str,
        path: &str,
        data: &[u8],
        mode: u32,
    ) -> Result<(), String> {
        if let Ok(Some((actual_mode, size, _))) = adb.sync_stat(serial, path)
            && actual_mode & 0o777 == mode
            && size as usize == data.len()
            && let Ok(existing) = adb.sync_recv(serial, path)
            && existing == data
        {
            return Ok(());
        }
        let temporary = format!("{path}.{}", next_suffix());
        let uploaded = adb
            .sync_send(serial, &temporary, mode, 1_700_000_000, data)
            .map_err(|error| error.to_string());
        let result = uploaded.and_then(|()| {
            checked_shell(
                adb,
                serial,
                &format!("chmod {mode:o} '{temporary}' && mv -f '{temporary}' '{path}'"),
            )
            .map(|_| ())
        });
        if result.is_err() {
            let _ = adb.shell(serial, &format!("rm -f '{temporary}'"));
        }
        result.map_err(|error| format!("install embedded agent {path}: {error}"))
    }

    pub fn connect_control(
        &self,
        adb: &AdbClient,
        serial: &str,
    ) -> Result<(RemoteClient, ForwardLease), String> {
        let socket = self.control_socket();
        let lease = forward(adb, serial, &socket)?;
        if let Some(client) = ping(lease.addr()) {
            return Ok((client, lease));
        }
        // Only one process can hold the device's UiAutomation slot: stale
        // agents from older builds must be stopped before launching this one.
        for running in control_processes(&checked_shell(adb, serial, "ps -A -o ARGS")?)?
            .into_iter()
            .filter(|running| *running != socket)
        {
            let _ = stop_control(adb, serial, &running);
        }
        let (dex, native) = self.deploy(adb, serial)?;
        launch(adb, serial, &dex, &native, [&socket, "", ""], 1280, "")?;
        wait_for_control_at(lease.addr()).map(|client| (client, lease))
    }

    /// Newest running box agent (highest PID), so a rollback restores the
    /// agent that was actually current, not some stale one from another build.
    fn newest_control_socket(adb: &AdbClient, serial: &str) -> Result<Option<String>, String> {
        let output = checked_shell(adb, serial, "ps -A -o PID,ARGS")?;
        let mut newest: Option<(u32, String)> = None;
        for line in output.lines() {
            let mut fields = line.split_whitespace();
            let Some(pid) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
                continue;
            };
            let args: Vec<&str> = fields.collect();
            if !args.contains(&"com.bizbox.boxagent.Server") {
                continue;
            }
            let Some(so_index) = args.iter().position(|arg| arg.ends_with(".so")) else {
                continue;
            };
            let Some(socket) = args.get(so_index + 1) else {
                continue;
            };
            let Some(id) = socket
                .strip_prefix("box_adb_")
                .and_then(|name| name.strip_suffix("_ctrl"))
            else {
                continue;
            };
            if id.len() != 24 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                continue;
            }
            if newest.as_ref().is_none_or(|(best, _)| pid > *best) {
                newest = Some((pid, (*socket).to_owned()));
            }
        }
        Ok(newest.map(|(_, socket)| socket))
    }

    /// Keep the currently running agent image so `rollback_control` can restore it.
    fn backup_current_control(&self, adb: &AdbClient, serial: &str) -> Result<(), String> {
        let Some(socket) = Self::newest_control_socket(adb, serial)? else {
            // Nothing running: keep any existing backup untouched.
            return Ok(());
        };
        let Some(id) = socket
            .strip_prefix("box_adb_")
            .and_then(|name| name.strip_suffix("_ctrl"))
        else {
            return Ok(());
        };
        let dex = format!("/data/local/tmp/box-adb-{id}.dex");
        let native = format!("/data/local/tmp/box-adb-{id}.so");
        if checked_shell(adb, serial, &format!("test -f '{dex}' && test -f '{native}'")).is_err() {
            return Ok(());
        }
        checked_shell(
            adb,
            serial,
            &format!(
                "cp -f '{dex}' {BACKUP_DEX} && cp -f '{native}' {BACKUP_SO} \
                 && chmod 644 {BACKUP_DEX} && chmod 755 {BACKUP_SO}"
            ),
        )?;
        Ok(())
    }

    /// Restore the image saved by the last `upgrade_control`.
    pub fn rollback_control(&self, adb: &AdbClient, serial: &str) -> Result<(), String> {
        checked_shell(
            adb,
            serial,
            &format!("test -f {BACKUP_DEX} && test -f {BACKUP_SO}"),
        )
        .map_err(|_| "no rollback image on this device (run upgrade-agent first)".to_owned())?;
        let socket = self.control_socket();
        for running in control_processes(&checked_shell(adb, serial, "ps -A -o ARGS")?)? {
            stop_control(adb, serial, &running)?;
        }
        let dex = format!("/data/local/tmp/box-adb-{}.dex", self.id);
        let native = format!("/data/local/tmp/box-adb-{}.so", self.id);
        checked_shell(
            adb,
            serial,
            &format!(
                "cp -f {BACKUP_DEX} '{dex}' && cp -f {BACKUP_SO} '{native}' \
                 && chmod 644 '{dex}' && chmod 755 '{native}'"
            ),
        )?;
        let lease = forward(adb, serial, &socket)?;
        launch(adb, serial, &dex, &native, [&socket, "", ""], 1280, "")?;
        wait_for_control_at(lease.addr()).map(|_| ())
    }

    /// Hand off Android's single UiAutomation session on an explicitly selected device.
    pub fn upgrade_control(&self, adb: &AdbClient, serial: &str) -> Result<(), String> {
        self.backup_current_control(adb, serial)?;
        let current = self.control_socket();
        let sockets = control_processes(&checked_shell(adb, serial, "ps -A -o ARGS")?)?;
        let previous: Vec<_> = sockets
            .iter()
            .filter(|socket| **socket != current)
            .collect();

        if !previous.is_empty() {
            // A new daemon launched before the handoff must reconnect UiAutomation as well.
            for socket in previous
                .into_iter()
                .chain(sockets.iter().filter(|s| **s == current))
            {
                stop_control(adb, serial, socket)?;
            }
        }
        self.connect_control(adb, serial).map(|_| ())
    }

    pub fn start_mirror(
        &self,
        adb: &AdbClient,
        serial: &str,
        video: bool,
        audio: bool,
        max_size: u32,
        video_config: &box_proto::MirrorVideoConfig,
    ) -> Result<MirrorSession, String> {
        let prefix = format!("box_adb_m_{}", next_suffix());
        let control = format!("{prefix}_c");
        let video_name = if video {
            format!("{prefix}_v")
        } else {
            String::new()
        };
        let audio_name = if audio {
            format!("{prefix}_a")
        } else {
            String::new()
        };
        let control_forward = forward(adb, serial, &control)?;
        let video_forward = if video {
            Some(forward(adb, serial, &video_name)?)
        } else {
            None
        };
        let audio_forward = if audio {
            Some(forward(adb, serial, &audio_name)?)
        } else {
            None
        };
        let (dex, native) = self.deploy(adb, serial)?;
        let pid = launch(
            adb,
            serial,
            &dex,
            &native,
            [&control, &video_name, &audio_name],
            max_size,
            &video_config.encode(),
        )?;
        Ok(MirrorSession {
            adb: adb.clone(),
            serial: serial.to_owned(),
            control,
            pid,
            control_forward,
            video_forward,
            audio_forward,
        })
    }
}

fn control_processes(output: &str) -> Result<Vec<String>, String> {
    let mut sockets = Vec::new();
    for line in output.lines() {
        let mut args = line.split_whitespace();
        let Some("com.pixel5remote.Server" | "com.bizbox.boxagent.Server") = args.find(|arg| {
            matches!(
                *arg,
                "com.pixel5remote.Server" | "com.bizbox.boxagent.Server"
            )
        }) else {
            continue;
        };
        let (Some(native), Some(control)) = (args.next(), args.next()) else {
            continue;
        };
        if native == "/data/local/tmp/libbox_agent.so" && control == "pixel5_remote_ctrl" {
            if args.any(|arg| arg == "pixel5_remote_vid") {
                return Err(
                    "close the legacy mirror on this device before upgrading the agent".to_owned(),
                );
            }
        } else {
            let Some(id) = control
                .strip_prefix("box_adb_")
                .and_then(|name| name.strip_suffix("_ctrl"))
            else {
                continue;
            };
            if id.len() != 24
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || native != format!("/data/local/tmp/box-adb-{id}.so")
            {
                continue;
            }
        }
        let control = control.to_owned();
        if !sockets.contains(&control) {
            sockets.push(control);
        }
    }
    Ok(sockets)
}

fn control_running(adb: &AdbClient, serial: &str, socket: &str) -> Result<bool, String> {
    Ok(control_processes(&checked_shell(adb, serial, "ps -A -o ARGS")?)?
        .iter()
        .any(|running| running == socket))
}

fn wait_until_gone(
    adb: &AdbClient,
    serial: &str,
    socket: &str,
    attempts: u32,
) -> Result<bool, String> {
    for _ in 0..attempts {
        if !control_running(adb, serial, socket)? {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(120));
    }
    Ok(false)
}

fn stop_control(adb: &AdbClient, serial: &str, socket: &str) -> Result<(), String> {
    let lease = forward(adb, serial, socket)?;
    // The app_process main thread can exit before the shutdown reply is written,
    // and a stale agent may not speak the protocol at all: never block the
    // upgrade on a graceful reply.
    let shutdown = wait_for_control_at_attempts_with(lease.addr(), 5, Duration::from_millis(600))
        .and_then(|mut client| {
            client
                .shutdown()
                .map_err(|error| format!("stop previous agent {socket}: {error:?}"))
        });
    if wait_until_gone(adb, serial, socket, 10)? {
        return Ok(());
    }
    // Unresponsive or refusing to exit: terminate the process directly.
    let _ = checked_shell(adb, serial, &format!("pkill -f '{socket}'"));
    if wait_until_gone(adb, serial, socket, 20)? {
        return Ok(());
    }
    Err(shutdown
        .err()
        .unwrap_or_else(|| format!("previous agent {socket} did not exit on {serial}")))
}

pub struct MirrorSession {
    adb: AdbClient,
    serial: String,
    control: String,
    pid: u32,
    pub control_forward: ForwardLease,
    pub video_forward: Option<ForwardLease>,
    pub audio_forward: Option<ForwardLease>,
}

impl Drop for MirrorSession {
    fn drop(&mut self) {
        let pid = self.pid;
        let control = &self.control;
        // The unique socket argument identifies our process even if Android recycles the PID.
        let _ = self.adb.shell(&self.serial, &format!(
            "if tr '\\000' '\\n' < /proc/{pid}/cmdline 2>/dev/null | grep -Fxq '{control}'; then kill {pid}; fi"
        ));
    }
}

fn checked_shell(adb: &AdbClient, serial: &str, cmd: &str) -> Result<String, String> {
    let result = adb
        .shell_v2(serial, cmd)
        .map_err(|error| error.to_string())?;
    match result.exit_code {
        Some(0) => Ok(result.stdout_lossy()),
        status => Err(format!(
            "agent command returned {status:?}: {}",
            result.stderr_lossy().trim()
        )),
    }
}

fn forward(adb: &AdbClient, serial: &str, socket: &str) -> Result<ForwardLease, String> {
    adb.acquire_fresh_forward(serial, &format!("localabstract:{socket}"))
        .map_err(|error| format!("forward agent socket {socket}: {error}"))
}

fn launch_command(
    dex: &str,
    native: &str,
    [control, video, audio]: [&str; 3],
    max_size: u32,
    video_config: &str,
) -> String {
    let mut command = format!(
        "CLASSPATH='{dex}' nohup app_process / com.bizbox.boxagent.Server '{native}' '{control}' '{video}' '{audio}' {max_size}"
    );
    if !video_config.is_empty() {
        command.push_str(&format!(" '{video_config}'"));
    }
    command.push_str(" </dev/null >/dev/null 2>&1 & echo $!");
    command
}

fn launch(
    adb: &AdbClient,
    serial: &str,
    dex: &str,
    native: &str,
    sockets: [&str; 3],
    max_size: u32,
    video_config: &str,
) -> Result<u32, String> {
    let command = launch_command(dex, native, sockets, max_size, video_config);
    let output = checked_shell(adb, serial, &command)?;
    output
        .trim()
        .parse()
        .map_err(|_| "agent startup did not return a PID".to_owned())
}

fn ping(addr: SocketAddr) -> Option<RemoteClient> {
    ping_with_timeout(addr, Duration::from_secs(30))
}

fn ping_with_timeout(addr: SocketAddr, timeout: Duration) -> Option<RemoteClient> {
    let mut client = RemoteClient::connect_with_timeout(addr, timeout).ok()?;
    (client.ping(1).ok() == Some(1)).then_some(client)
}

pub fn wait_for_control(port: u16) -> Result<RemoteClient, String> {
    wait_for_control_at(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
}

fn wait_for_control_at(addr: SocketAddr) -> Result<RemoteClient, String> {
    // app_process + UiAutomation startup can take well over 5 s on slow
    // hardware and emulator images; wait up to ~18 s.
    wait_for_control_at_attempts_with(addr, 150, Duration::from_secs(15))
}

fn wait_for_control_at_attempts_with(
    addr: SocketAddr,
    attempts: u32,
    timeout: Duration,
) -> Result<RemoteClient, String> {
    for _ in 0..attempts {
        if let Some(client) = ping_with_timeout(addr, timeout) {
            return Ok(client);
        }
        thread::sleep(Duration::from_millis(120));
    }
    Err("timed out waiting for the embedded box-adb agent".to_owned())
}

#[cfg(test)]
mod tests {
    use super::control_processes;

    #[test]
    fn upgrade_recognizes_box_control_agents_and_leaves_other_processes_alone() {
        let processes = "+app_process / com.pixel5remote.Server /data/local/tmp/libbox_agent.so pixel5_remote_ctrl 1280\n\
app_process / com.bizbox.boxagent.Server /data/local/tmp/box-adb-0123456789abcdef01234567.so box_adb_0123456789abcdef01234567_ctrl 1280\n\
app_process / com.bizbox.boxagent.Server /data/local/tmp/other.so box_adb_0123456789abcdef01234567_ctrl 1280\n\
app_process / unrelated.Server /data/local/tmp/libbox_agent.so other_ctrl 1280\n";
        assert_eq!(
            control_processes(processes).unwrap(),
            [
                "pixel5_remote_ctrl",
                "box_adb_0123456789abcdef01234567_ctrl"
            ]
        );
        let mirror = "app_process / com.pixel5remote.Server /data/local/tmp/libbox_agent.so pixel5_remote_ctrl pixel5_remote_vid 1280";
        assert!(control_processes(mirror).is_err());
    }

    #[test]
    fn launch_command_appends_mirror_video_config() {
        let command = super::launch_command(
            "classes.dex",
            "/data/local/tmp/libbox_agent.so",
            ["ctrl", "vid", "aud"],
            1280,
            "new_display=1920x1080/420",
        );
        assert!(command.contains(
            "'/data/local/tmp/libbox_agent.so' 'ctrl' 'vid' 'aud' 1280 'new_display=1920x1080/420' </dev/null"
        ));
        let default = super::launch_command(
            "classes.dex",
            "/data/local/tmp/libbox_agent.so",
            ["ctrl", "vid", "aud"],
            1280,
            "",
        );
        assert!(default.contains(
            "'/data/local/tmp/libbox_agent.so' 'ctrl' 'vid' 'aud' 1280 </dev/null"
        ));
        assert!(!default.contains("''"));
    }

    #[test]
    fn launch_command_passes_empty_sockets_when_streams_are_disabled() {
        let command = super::launch_command(
            "classes.dex",
            "/data/local/tmp/libbox_agent.so",
            ["ctrl", "", ""],
            1280,
            "",
        );
        assert!(command.contains(
            "'/data/local/tmp/libbox_agent.so' 'ctrl' '' '' 1280 </dev/null"
        ));
    }
}
