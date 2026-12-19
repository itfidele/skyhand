use super::Gate;
use anyhow::{Context, Result, bail};
use skyhand_perception::linux::Display;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Executable names, most specific to GNOME first, then other desktops. Only
/// these may be started. Never pass model text to a shell or a search path.
fn known(name: &str) -> &'static [&'static str] {
    match name {
        "calculator" => &["gnome-calculator", "kcalc", "mate-calc", "galculator"],
        "files" | "file manager" => &["nautilus", "dolphin", "nemo", "thunar", "caja", "pcmanfm"],
        "text editor" => &[
            "gnome-text-editor",
            "gedit",
            "kwrite",
            "xed",
            "mousepad",
            "pluma",
        ],
        _ => &[],
    }
}

fn targets(name: &str) -> Result<Vec<&str>> {
    Ok(match name {
        "sh" | "bash" | "zsh" | "fish" | "code" | "codium" | "konsole" | "xterm" | "kitty"
        | "kgx" | "ptyxis" | "foot" | "wezterm" | "tilix" | "terminator" => {
            bail!("Command surfaces are blocked")
        }
        "google chrome" => vec!["chrome"],
        "brave browser" => vec!["brave"],
        _ if known(name).is_empty() => vec![name],
        _ => known(name).to_vec(),
    })
}

pub(super) fn activate(name: &str, check: Gate) -> Result<()> {
    let name = name.trim().to_lowercase();
    let targets = targets(&name)?;
    let display = Display::new()?;
    let window = display.windows()?.into_iter().rev().find(|xid| {
        display
            .process(*xid)
            .is_ok_and(|(_, app)| targets.contains(&app.to_lowercase().as_str()))
    });
    if let Some(window) = window {
        check()?;
        return display.focus(window);
    }
    let program = known(&name)
        .iter()
        .map(|app| Path::new("/usr/bin").join(app))
        .find(|path| path.is_file())
        .context("Open this app first to permit switching")?;
    start(program, &[], check)
}

/// Open an address that search_url() built, in the default browser.
pub(super) fn browse(url: &str, check: Gate) -> Result<()> {
    start(Path::new("/usr/bin/xdg-open").into(), &[url], check)
        .context("Could not open the web browser")
}

fn start(program: PathBuf, args: &[&str], check: Gate) -> Result<()> {
    check()?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_are_blocked_and_unknown_apps_only_switch() {
        assert!(targets("konsole").is_err());
        assert_eq!(targets("google chrome").unwrap(), ["chrome"]);
        assert_eq!(targets("gimp").unwrap(), ["gimp"]);
        assert!(known("gimp").is_empty());
    }
}
