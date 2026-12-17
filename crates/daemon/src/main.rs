#![cfg_attr(windows, windows_subsystem = "windows")]
fn main() -> anyhow::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("__overlay") {
        skyhand_overlay::serve()
    } else {
        skyhand_daemon::serve()
    }
}
