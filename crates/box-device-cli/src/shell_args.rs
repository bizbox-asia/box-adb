//! Parse adb-compatible `shell` PTY flags (`-t`, `-T`, `-n`).

pub(crate) struct ShellArgs {
    pub(crate) pty_requests: usize,
    pub(crate) no_pty: bool,
    pub(crate) close_stdin: bool,
    pub(crate) command: String,
}

/// Split `shell [-t|-T|-n]... [--] <command...>`.
pub(crate) fn parse(args: &[String]) -> ShellArgs {
    let mut pty_requests = 0;
    let mut no_pty = false;
    let mut close_stdin = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-t" => pty_requests += 1,
            "-T" => no_pty = true,
            "-n" => close_stdin = true,
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
        idx += 1;
    }
    ShellArgs {
        pty_requests,
        no_pty,
        close_stdin,
        command: args[idx..].join(" "),
    }
}

/// Decide whether to request a remote PTY, mirroring adb.
///
/// One `-t` only allocates a PTY when local stdin is a terminal (adb warns
/// otherwise); two `-t` flags force it. `-T` always disables it.
pub(crate) fn resolve_pty(
    pty_requests: usize,
    no_pty: bool,
    stdin_is_terminal: bool,
) -> (bool, bool) {
    if no_pty {
        return (false, false);
    }
    match pty_requests {
        0 => (stdin_is_terminal, false),
        1 if stdin_is_terminal => (true, false),
        1 => (false, true),
        _ => (true, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn parses_flags_and_keeps_the_command_intact() {
        let parsed = parse(&args(&["-t", "-n", "echo", "-t", "hi"]));
        assert_eq!(parsed.pty_requests, 1);
        assert!(parsed.close_stdin);
        assert!(!parsed.no_pty);
        assert_eq!(parsed.command, "echo -t hi");
    }

    #[test]
    fn double_dash_stops_flag_parsing() {
        let parsed = parse(&args(&["-T", "--", "-t", "echo"]));
        assert!(parsed.no_pty);
        assert_eq!(parsed.command, "-t echo");
    }

    #[test]
    fn pty_resolution_matches_adb() {
        assert_eq!(resolve_pty(0, false, true), (true, false));
        assert_eq!(resolve_pty(0, false, false), (false, false));
        assert_eq!(resolve_pty(1, false, true), (true, false));
        assert_eq!(resolve_pty(1, false, false), (false, true));
        assert_eq!(resolve_pty(2, false, false), (true, false));
        assert_eq!(resolve_pty(2, true, true), (false, false));
    }
}
