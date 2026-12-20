use super::Gate;
use anyhow::{Context, Result, bail};
use skyhand_core::Browser;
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

pub fn matches_app(requested: &str, observed: &str) -> bool {
    let name = requested.trim().to_lowercase();
    !name.is_empty()
        && targets(&name).is_ok_and(|names| names.contains(&observed.to_lowercase().as_str()))
}

fn targets(name: &str) -> Result<Vec<&str>> {
    Ok(match name {
        "sh" | "bash" | "zsh" | "fish" | "code" | "codium" | "konsole" | "xterm" | "kitty"
        | "kgx" | "ptyxis" | "foot" | "wezterm" | "tilix" | "terminator" => {
            bail!("Command surfaces are blocked")
        }
        "google chrome" => vec!["chrome"],
        "microsoft edge" => vec!["msedge"],
        "firefox" => vec!["firefox", "firefox-esr"],
        "brave browser" => vec!["brave"],
        _ if known(name).is_empty() => vec![name],
        _ => known(name).to_vec(),
    })
}

// The launch path always comes from this list, even if an application
// with the same display name happens to be running elsewhere.
fn browser_paths(browser: Browser) -> &'static [&'static str] {
    match browser {
        Browser::Chrome => &["/usr/bin/google-chrome", "/usr/bin/google-chrome-stable"],
        Browser::Firefox => &[
            "/usr/bin/firefox",
            "/usr/bin/firefox-esr",
            "/snap/bin/firefox",
        ],
        Browser::Edge => &["/usr/bin/microsoft-edge", "/usr/bin/microsoft-edge-stable"],
        Browser::Brave => &["/usr/bin/brave-browser", "/usr/bin/brave-browser-stable"],
        Browser::Safari => &[],
    }
}

fn browser_program(browser: Browser) -> Result<PathBuf> {
    browser_paths(browser)
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .with_context(|| {
            format!(
                "Could not find {}. Try your default browser.",
                browser.name()
            )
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
        return display
            .focus(window)
            .context(crate::Partial)
            .context("Could not confirm the focus change. Check which app is active.");
    }
    if let Some(browser) = Browser::parse(&name).filter(|b| b.name().eq_ignore_ascii_case(&name)) {
        return start(browser_program(browser)?, &[], check);
    }
    let program = known(&name)
        .iter()
        .map(|app| Path::new("/usr/bin").join(app))
        .find(|path| path.is_file())
        .context(crate::Missing)?;
    start(program, &[], check)
}

/// Only accept addresses from Site::url or search_url.
pub(super) fn browse(url: &str, browser: Option<Browser>, check: Gate) -> Result<()> {
    let program = match browser {
        Some(browser) => browser_program(browser)?,
        None => PathBuf::from("/usr/bin/xdg-open"),
    };
    start(program, &[url], check).context("Could not open the web browser")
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

    #[test]
    fn follow_up_checks_use_the_same_exact_targets_as_activation() {
        assert!(matches_app("Text Editor", "gedit"));
        assert!(matches_app("Google Chrome", "chrome"));
        assert!(!matches_app("Google Chrome", "chrome-helper"));
        assert!(!matches_app("konsole", "konsole"));
        assert!(!matches_app("", ""));
    }

    #[test]
    fn explicit_browsers_use_fixed_absolute_paths_and_never_fall_back() {
        for browser in [
            Browser::Chrome,
            Browser::Edge,
            Browser::Firefox,
            Browser::Brave,
        ] {
            assert!(!browser_paths(browser).is_empty());
            assert!(
                browser_paths(browser)
                    .iter()
                    .all(|path| Path::new(path).is_absolute())
            );
        }
        assert!(browser_program(Browser::Safari).is_err());
    }
}
