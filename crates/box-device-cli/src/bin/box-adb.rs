use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

const ADAPTER_ACTIVE: &str = "BOX_ADB_ADAPTER_ACTIVE";

fn arguments(args: Vec<OsString>) -> Result<Vec<String>, String> {
    args.into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "Box arguments must be UTF-8".to_owned())
        })
        .collect()
}

fn same_executable(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(left), Ok(right)) = (fs::metadata(left), fs::metadata(right)) {
            return (left.dev(), left.ino()) == (right.dev(), right.ino());
        }
    }
    false
}

fn platform_tools() -> Result<PathBuf, String> {
    let this = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|error| error.to_string())?;
    let configured = env::var_os("BOX_ADB_ADB_PATH");
    let adb_name = if cfg!(windows) { "adb.exe" } else { "adb" };
    let path = env::var_os("PATH").unwrap_or_default();
    let mut candidates = env::split_paths(&path).map(|dir| dir.join(adb_name));
    let mut canonical = |path: PathBuf| {
        let path = fs::canonicalize(path).ok()?;
        let metadata = fs::metadata(&path).ok()?;
        if !metadata.is_file() || same_executable(&path, &this) {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        Some(path)
    };
    match configured {
        Some(path) => canonical(path.into()).ok_or_else(|| {
            "BOX_ADB_ADB_PATH must point to an executable Platform Tools adb, distinct from box-adb".to_owned()
        }),
        None => candidates.find_map(&mut canonical).ok_or_else(|| {
            "Platform Tools adb was not found on PATH. Set BOX_ADB_ADB_PATH to its executable.".to_owned()
        }),
    }
}

fn adb_compat(args: Vec<OsString>) -> Result<(), String> {
    if env::var_os(ADAPTER_ACTIVE).is_some() {
        return Err("recursive Platform Tools adapter invocation".to_owned());
    }
    let executable = platform_tools()?;
    let mut command = Command::new(executable);
    command.args(args).env(ADAPTER_ACTIVE, "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("launch Platform Tools adb: {}", command.exec()))
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .map_err(|error| format!("launch Platform Tools adb: {error}"))?;
        process::exit(status.code().unwrap_or(1));
    }
}

fn mirror(args: Vec<OsString>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return box_mirror::run(&arguments(args)?);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = args;
        Err("box-adb mirror is available on macOS".to_owned())
    }
}

fn run() -> Result<(), String> {
    let mut argv = env::args_os();
    let name = argv.next().unwrap_or_default();
    let name = Path::new(&name)
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("box-adb");
    let mut args: Vec<_> = argv.collect();
    match name {
        "box-device-cli" => return box_device_cli::run(&arguments(args)?),
        "box-device-mcp" => {
            box_device_mcp::run_stdio();
            return Ok(());
        }
        "box-mirror" => return mirror(args),
        _ => {}
    }
    match args.first().and_then(|arg| arg.to_str()) {
        Some("device") => {
            let args = arguments(args.split_off(1))?;
            match args.first().map(String::as_str) {
                Some("--version" | "-V" | "version") => {
                    println!("box-adb {}", env!("CARGO_PKG_VERSION"));
                    Ok(())
                }
                None | Some("--help" | "-h" | "help") => {
                    println!(
                        "{}",
                        box_device_cli::usage().replace("box-device-cli", "box-adb device")
                    );
                    Ok(())
                }
                _ => box_device_cli::run(&args),
            }
        }
        Some("mcp") => {
            if args.len() != 1 {
                return Err("usage: box-adb mcp".to_owned());
            }
            box_device_mcp::run_stdio();
            Ok(())
        }
        Some("mirror") => mirror(args.split_off(1)),
        Some("agent-info") if args.len() == 1 => {
            let agent = box_device_client::agent::embedded()
                .ok_or("this build has no embedded Android agent")?;
            println!("agent-id={}", agent.id);
            Ok(())
        }
        _ => adb_compat(args),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("box-adb: {error}");
        process::exit(1);
    }
}
