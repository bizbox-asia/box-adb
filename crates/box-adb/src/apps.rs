//! App lifecycle over ADB: install, uninstall, list and launch.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::client::AdbClient;
use crate::error::AdbError;
use crate::shell::ShellResult;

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

/// Options passed to `pm install` when installing an APK via [`AdbClient::install_apk_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InstallOptions {
    pub replace: bool,
    pub allow_test: bool,
    pub allow_downgrade: bool,
    pub grant_permissions: bool,
    pub forward_lock: bool,
}

impl AdbClient {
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
        let mut cmd = format!("pm install{}", install_flags(options));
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

    /// Push and install several APKs (split APKs of one app) in a single `pm`
    /// install session, keeping the same install flags as [`Self::install_apk_with_options`].
    pub fn install_apks_with_options(
        &self,
        serial: &str,
        local_apks: &[&Path],
        options: InstallOptions,
    ) -> Result<ShellResult, AdbError> {
        static INSTALL_SEQ: AtomicUsize = AtomicUsize::new(0);
        if local_apks.is_empty() {
            return Err(AdbError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "install-multiple requires at least one APK".to_owned(),
            )));
        }
        let mut pushed: Vec<(String, u64)> = Vec::with_capacity(local_apks.len());
        let mut total_size = 0u64;
        for (index, apk) in local_apks.iter().enumerate() {
            if !apk.is_file() {
                for (remote, _) in &pushed {
                    let _ = self.shell_v2(serial, &format!("rm -f '{remote}'"));
                }
                return Err(AdbError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("not a regular file: {}", apk.display()),
                )));
            }
            let data = std::fs::read(apk)?;
            let seq = INSTALL_SEQ.fetch_add(1, Ordering::Relaxed);
            let remote = format!(
                "/data/local/tmp/_box_install_{}_{seq}_{index}.apk",
                std::process::id()
            );
            if let Err(error) = self.sync_send(serial, &remote, 0o644, 1_700_000_000, &data) {
                for (remote, _) in &pushed {
                    let _ = self.shell_v2(serial, &format!("rm -f '{remote}'"));
                }
                return Err(error);
            }
            total_size += data.len() as u64;
            pushed.push((remote, data.len() as u64));
        }
        let install_client = Self {
            addr: self.addr,
            timeout: self.timeout.max(Duration::from_secs(120)),
        };
        let result = run_install_session(
            &mut |cmd| install_client.shell_v2(serial, cmd),
            &pushed,
            options,
            total_size,
        );
        for (remote, _) in &pushed {
            let _ = self.shell_v2(serial, &format!("rm -f '{remote}'"));
        }
        result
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

    /// Force-stop an app by package name (`am force-stop`).
    pub fn force_stop_app(&self, serial: &str, package: &str) -> Result<String, AdbError> {
        validate_android_package(package)?;
        self.shell(serial, &format!("am force-stop {package}"))
    }
}

/// `pm install` flags shared by the single-APK and session installs.
fn install_flags(options: InstallOptions) -> String {
    let mut flags = String::new();
    if options.replace {
        flags.push_str(" -r");
    }
    if options.allow_test {
        flags.push_str(" -t");
    }
    if options.allow_downgrade {
        flags.push_str(" -d");
    }
    if options.grant_permissions {
        flags.push_str(" -g");
    }
    if options.forward_lock {
        flags.push_str(" -l");
    }
    flags
}

/// `pm install-create` command for a session of `total_size` bytes.
pub(crate) fn install_create_command(options: InstallOptions, total_size: u64) -> String {
    format!("pm install-create{} -S {total_size}", install_flags(options))
}

/// Extract the session id from `pm install-create` output
/// (`Success: created install session [1234]`).
pub(crate) fn parse_install_session_id(output: &str) -> Option<u32> {
    let start = output.find('[')? + 1;
    let end = output[start..].find(']')? + start;
    output[start..end].trim().parse().ok()
}

/// Run one install session: create it, write every pushed APK, then commit
/// (or abandon the session when a write fails).
pub(crate) fn run_install_session(
    shell: &mut impl FnMut(&str) -> Result<ShellResult, AdbError>,
    apks: &[(String, u64)],
    options: InstallOptions,
    total_size: u64,
) -> Result<ShellResult, AdbError> {
    let create = shell(&install_create_command(options, total_size))?;
    let output = format!("{}{}", create.stdout_lossy(), create.stderr_lossy());
    let session = parse_install_session_id(&output).ok_or_else(|| {
        AdbError::DeviceFail(format!(
            "could not create install session: {}",
            output.trim()
        ))
    })?;

    let mut failure = None;
    for (index, (remote, size)) in apks.iter().enumerate() {
        let cmd = format!("pm install-write -S {size} {session} split{index} '{remote}'");
        match shell(&cmd) {
            Ok(out) => {
                let text = format!("{}{}", out.stdout_lossy(), out.stderr_lossy());
                if out.exit_code.is_some_and(|code| code != 0) || text.contains("Failure") {
                    failure = Some(AdbError::DeviceFail(format!(
                        "install-write failed: {}",
                        text.trim()
                    )));
                    break;
                }
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    if let Some(error) = failure {
        let _ = shell(&format!("pm install-abandon {session}"));
        return Err(error);
    }

    let out = shell(&format!("pm install-commit {session}"))?;
    let text = format!("{}{}", out.stdout_lossy(), out.stderr_lossy());
    if out.exit_code.is_some_and(|code| code != 0) || text.contains("Failure") {
        return Err(AdbError::DeviceFail(format!(
            "install-commit failed: {}",
            text.trim()
        )));
    }
    Ok(out)
}
