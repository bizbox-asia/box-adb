//! CLI command implementations, grouped by family.

mod device;
mod host;
mod ports_text;
mod system_apps;
mod ui_input;

pub(crate) use device::{print_devices, run as run_device};
pub(crate) use host::{
    parse_wait_command, run as run_host, run_mdns, run_wait, selector as host_selector,
    wait_options,
};
pub(crate) use ports_text::run as run_ports_text;
pub(crate) use system_apps::run as run_system_apps;
pub(crate) use ui_input::run as run_ui_input;

