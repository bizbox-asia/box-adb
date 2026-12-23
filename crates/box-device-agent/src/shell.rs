//! Persistent shell worker used by `ExecShell`.
//!
//! One `/system/bin/sh` process is kept alive and commands are delimited with a
//! sentinel line, exactly like the old Java worker. `/bin/sh` is used on the
//! host so the logic is covered by ordinary unit tests.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const SENTINEL: &str = "__BOX_SH_DONE_9F3A__";

/// Run a command on the shared worker, respawning it after an I/O error.
pub fn run(command: &str) -> std::io::Result<String> {
    static SHELL: std::sync::Mutex<Option<PersistentShell>> = std::sync::Mutex::new(None);
    let mut guard = SHELL.lock().unwrap_or_else(|error| error.into_inner());
    if guard.is_none() {
        *guard = Some(PersistentShell::spawn()?);
    }
    let shell = guard.as_mut().expect("shell was just spawned");
    match shell.run(command) {
        Ok(output) => Ok(output),
        Err(error) => {
            *guard = None;
            Err(error)
        }
    }
}

pub struct PersistentShell {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl PersistentShell {
    pub fn spawn() -> std::io::Result<Self> {
        let shell = if cfg!(target_os = "android") {
            "/system/bin/sh"
        } else {
            "/bin/sh"
        };
        let mut child = Command::new(shell)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        Ok(Self {
            child,
            stdin: BufWriter::new(stdin),
            stdout: BufReader::new(stdout),
        })
    }

    /// Run one command and return its stdout (each line keeps its newline).
    pub fn run(&mut self, command: &str) -> std::io::Result<String> {
        self.stdin.write_all(command.as_bytes())?;
        self.stdin.write_all(b"\necho ")?;
        self.stdin.write_all(SENTINEL.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;

        let mut out = String::new();
        loop {
            let mut line = String::new();
            if self.stdout.read_line(&mut line)? == 0 {
                break;
            }
            if line.trim_end() == SENTINEL {
                break;
            }
            out.push_str(&line);
        }
        Ok(out)
    }
}

impl Drop for PersistentShell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_commands_in_order_and_keeps_state() {
        let mut shell = PersistentShell::spawn().unwrap();
        assert_eq!(shell.run("echo hello").unwrap(), "hello\n");
        assert_eq!(shell.run("x=42; echo $x").unwrap(), "42\n");
        assert_eq!(shell.run("echo $x").unwrap(), "42\n");
        assert_eq!(shell.run("false; echo after").unwrap(), "after\n");
    }

    #[test]
    fn empty_and_multiline_commands_work() {
        let mut shell = PersistentShell::spawn().unwrap();
        assert_eq!(shell.run("").unwrap(), "");
        assert_eq!(shell.run("echo a; echo b").unwrap(), "a\nb\n");
    }
}
