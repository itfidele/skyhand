#![cfg_attr(windows, windows_subsystem = "windows")]
use skyhand_core::{PRODUCT, VERSION};

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-V") => {
            println!("{PRODUCT} {VERSION}");
            Ok(())
        }
        Some("--quit-if-idle") => skyhand_daemon::quit_if_idle(),
        Some("__overlay") => skyhand_overlay::serve(),
        _ => skyhand_daemon::serve(),
    }
}
