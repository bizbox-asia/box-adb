//! adb-compatible host commands: device state queries, `exec-out` and `wait-for-*`.

use std::collections::BTreeMap;

use box_adb::{AdbClient, HostSelector, HostTransport, WaitOptions, WaitState};

use crate::target::pick_serial_with_transport;

/// Build the host selector, resolving aliases and `ANDROID_SERIAL`.
pub(crate) fn selector(
    target: Option<&str>,
    transport: HostTransport,
    aliases: &BTreeMap<String, String>,
) -> HostSelector {
    let env_target = std::env::var("ANDROID_SERIAL")
        .ok()
        .filter(|serial| !serial.is_empty());
    let serial = target.or(env_target.as_deref()).map(|target| {
        aliases
            .get(target)
            .cloned()
            .unwrap_or_else(|| target.to_owned())
    });
    HostSelector { serial, transport }
}

/// Parse `wait-for-[<transport>-]<state>` into an optional transport and state.
pub(crate) fn parse_wait_command(cmd: &str) -> Option<(Option<HostTransport>, WaitState)> {
    let rest = cmd.strip_prefix("wait-for-")?;
    let (transport, state) = match rest.split_once('-') {
        Some((transport, state)) if HostTransport::parse(transport).is_some() => {
            (HostTransport::parse(transport), state)
        }
        _ => (None, rest),
    };
    WaitState::parse(state).map(|state| (transport, state))
}

/// Run `get-state`, `get-serialno`, `get-devpath` or `exec-out`.
pub(crate) fn run(
    client: &AdbClient,
    cmd: &str,
    args: &[String],
    global_target: Option<&str>,
    transport: HostTransport,
    aliases: &BTreeMap<String, String>,
    prog: &str,
) -> Result<(), String> {
    match cmd {
        "get-state" | "get-serialno" | "get-devpath" => {
            let selector = selector(global_target, transport, aliases);
            let value = match cmd {
                "get-state" => client.get_state(&selector),
                "get-serialno" => client.get_serialno(&selector),
                _ => client.get_devpath(&selector),
            }
            .map_err(|error| error.to_string())?;
            println!("{value}");
        }
        "exec-out" => {
            let command = args[1..].join(" ");
            if command.is_empty() {
                return Err(format!("usage: {prog} exec-out <command...>"));
            }
            let serial = pick_serial_with_transport(client, global_target, aliases, transport)?;
            let mut stdout = std::io::stdout().lock();
            client
                .exec_out_stream(&serial, &command, &mut stdout)
                .map_err(|error| error.to_string())?;
        }
        "mdns" => {
            let mut out = String::new();
            run_mdns(client, args, &mut out)?;
            print!("{out}");
        }
        _ => unreachable!("routed by dispatcher: {cmd}"),
    }
    Ok(())
}

/// Run `mdns services` or `mdns check`, appending adb-compatible output to `out`.
pub(crate) fn run_mdns(
    client: &AdbClient,
    args: &[String],
    out: &mut String,
) -> Result<(), String> {
    let sub = args
        .get(1)
        .map(String::as_str)
        .ok_or_else(|| "mdns requires an argument".to_owned())?;
    if !matches!(sub, "services" | "check") {
        return Err(format!("unknown mdns command [{sub}]"));
    }
    if args.len() != 2 {
        return Err(format!("mdns {sub} doesn't take any arguments"));
    }
    match sub {
        "services" => {
            // adb prints the header before querying, then prints the server's
            // length-prefixed list followed by a newline.
            out.push_str("List of discovered mdns services\n");
            let services = client.mdns_services().map_err(|error| error.to_string())?;
            out.push_str(&services);
            out.push('\n');
        }
        "check" => {
            let check = client.mdns_check().map_err(|error| error.to_string())?;
            out.push_str(&check);
            out.push('\n');
        }
        _ => unreachable!("validated mdns subcommand"),
    }
    Ok(())
}

/// Build the wait options for a `wait-for-*` command.
pub(crate) fn wait_options(
    cmd: &str,
    target: Option<&str>,
    transport: HostTransport,
    aliases: &BTreeMap<String, String>,
) -> Result<WaitOptions, String> {
    let (command_transport, state) =
        parse_wait_command(cmd).ok_or_else(|| format!("unknown wait command {cmd:?}"))?;
    let selector = selector(target, transport, aliases);
    Ok(WaitOptions {
        selector: HostSelector {
            transport: command_transport.unwrap_or(selector.transport),
            ..selector
        },
        state,
    })
}

/// Block until a `wait-for-*` condition is met.
pub(crate) fn run_wait(
    client: &AdbClient,
    cmd: &str,
    target: Option<&str>,
    transport: HostTransport,
    aliases: &BTreeMap<String, String>,
) -> Result<(), String> {
    let options = wait_options(cmd, target, transport, aliases)?;
    client.wait_for(&options).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::parse_wait_command;
    use box_adb::{HostTransport, WaitState};

    #[test]
    fn parses_wait_for_states_and_transports() {
        assert_eq!(
            parse_wait_command("wait-for-device"),
            Some((None, WaitState::Device))
        );
        assert_eq!(
            parse_wait_command("wait-for-usb-recovery"),
            Some((Some(HostTransport::Usb), WaitState::Recovery))
        );
        assert_eq!(
            parse_wait_command("wait-for-local-sideload"),
            Some((Some(HostTransport::Local), WaitState::Sideload))
        );
        assert_eq!(
            parse_wait_command("wait-for-any-disconnect"),
            Some((Some(HostTransport::Any), WaitState::Disconnect))
        );
        assert_eq!(
            parse_wait_command("wait-for-bootloader"),
            Some((None, WaitState::Bootloader))
        );
        assert_eq!(parse_wait_command("wait-for-nonsense"), None);
        assert_eq!(parse_wait_command("get-state"), None);
    }
}
