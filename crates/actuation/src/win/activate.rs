use super::Gate;
use anyhow::{Context, Result, bail, ensure};
use skyhand_core::Browser;
use std::path::PathBuf;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM},
        System::{Com::CoTaskMemFree, SystemInformation::GetSystemDirectoryW, Threading::*},
        UI::{
            Shell::{
                FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
                KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellExecuteW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, GUID, HSTRING, PWSTR, w},
};

fn executable(hwnd: HWND) -> Option<String> {
    // SAFETY: the caller passes a top-level window handle. The process handle
    // is used for a single bounded query and closed even on query failure.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let status = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        status.ok()?;
        let path = String::from_utf16(path.get(..len as usize)?).ok()?;
        Some(
            std::path::Path::new(&path)
                .file_stem()?
                .to_str()?
                .to_ascii_lowercase(),
        )
    }
}

struct Search {
    target: String,
    window: Option<HWND>,
}
unsafe extern "system" fn find(hwnd: HWND, arg: LPARAM) -> BOOL {
    // SAFETY: EnumWindows borrows this stack object synchronously.
    unsafe {
        let search = &mut *(arg.0 as *mut Search);
        if search.window.is_none()
            && IsWindowVisible(hwnd).as_bool()
            && executable(hwnd).as_ref() == Some(&search.target)
        {
            search.window = Some(hwnd);
        }
    }
    BOOL(1)
}

fn install_path(browser: Browser) -> Option<&'static str> {
    Some(match browser {
        Browser::Chrome => r"Google\Chrome\Application\chrome.exe",
        Browser::Edge => r"Microsoft\Edge\Application\msedge.exe",
        Browser::Firefox => r"Mozilla Firefox\firefox.exe",
        Browser::Brave => r"BraveSoftware\Brave-Browser\Application\brave.exe",
        Browser::Safari => return None,
    })
}

fn folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the Shell owns the folder mapping. Copy the path before
    // releasing the returned COM allocation, even on conversion failure.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let result = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        result
    }
}

fn browser_program(browser: Browser) -> Result<PathBuf> {
    let suffix = install_path(browser).context("Browser unavailable on Windows")?;
    [
        FOLDERID_ProgramFiles,
        FOLDERID_ProgramFilesX86,
        FOLDERID_LocalAppData,
    ]
    .iter()
    .filter_map(folder)
    .map(|base| base.join(suffix))
    .find(|path| path.is_absolute() && path.is_file())
    .with_context(|| {
        format!(
            "Could not find {}. Try your default browser.",
            browser.name()
        )
    })
}

fn start(program: PathBuf, url: Option<&str>, check: Gate) -> Result<()> {
    check()?;
    let mut child = std::process::Command::new(program).args(url).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Only accept addresses from Site::url or search_url.
pub(super) fn browse(url: &str, browser: Option<Browser>, check: Gate) -> Result<()> {
    if let Some(browser) = browser {
        return start(browser_program(browser)?, Some(url), check);
    }
    check()?;
    // SAFETY: both strings are null terminated and outlive this call. The fixed
    // https scheme cannot start a program or a different protocol handler.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    ensure!(result.0 as usize > 32, "Could not open the web browser");
    Ok(())
}

fn target(name: &str) -> Result<&str> {
    Ok(match name.strip_suffix(".exe").unwrap_or(name) {
        "cmd" | "pwsh" | "powershell" | "code" | "windowsterminal" | "conhost" => {
            bail!("Command surfaces are blocked")
        }
        "calculator" | "calc" => "calculatorapp",
        "paint" => "mspaint",
        "file explorer" => "explorer",
        "microsoft edge" => "msedge",
        "google chrome" => "chrome",
        "brave browser" => "brave",
        other => other,
    })
}

pub fn matches_app(requested: &str, observed: &str) -> bool {
    let name = requested.trim().to_ascii_lowercase();
    target(&name).is_ok_and(|app| !app.is_empty() && app.eq_ignore_ascii_case(observed))
}

pub(super) fn activate(name: &str, check: Gate) -> Result<()> {
    let name = name.trim().to_ascii_lowercase();
    let target = target(&name)?;
    let mut search = Search {
        target: target.to_owned(),
        window: None,
    };
    // SAFETY: The callback never retains the stack pointer. Verify the current
    // owner again before changing the foreground window.
    unsafe {
        EnumWindows(Some(find), LPARAM((&mut search as *mut Search) as isize))?;
        if let Some(hwnd) = search.window {
            ensure!(
                executable(hwnd).as_deref() == Some(target),
                "Application changed"
            );
            check()?;
            let restored = IsIconic(hwnd).as_bool() && ShowWindowAsync(hwnd, SW_RESTORE).as_bool();
            if !SetForegroundWindow(hwnd).as_bool() {
                if restored {
                    return Err(anyhow::Error::msg(crate::Partial)
                        .context("The window may have been restored. Check which app is active."));
                }
                bail!("Windows denied focus");
            }
            return Ok(());
        }
    }
    if let Some(browser) = Browser::parse(&name).filter(|b| b.name().eq_ignore_ascii_case(&name)) {
        return start(browser_program(browser)?, None, check);
    }
    // Never pass model text to a shell, executable search path or URI handler.
    let app = match target {
        "calculatorapp" => "calc.exe",
        "notepad" => "notepad.exe",
        "mspaint" => "mspaint.exe",
        "explorer" => "explorer.exe",
        _ => bail!(crate::Missing),
    };
    let mut buf = [0; 1024];
    // SAFETY: windows-rs passes the actual capacity of this UTF-16 buffer.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    ensure!(len > 0 && len < buf.len(), "Cannot locate system directory");
    let mut base = std::path::PathBuf::from(String::from_utf16(&buf[..len])?);
    if app == "explorer.exe" {
        ensure!(base.pop(), "Cannot locate Windows directory");
    }
    start(base.join(app), None, check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_up_checks_require_the_expected_executable() {
        assert!(matches_app("File Explorer", "explorer"));
        assert!(matches_app("Paint", "MSPaint"));
        assert!(matches_app("Google Chrome", "chrome"));
        assert!(!matches_app("Google Chrome", "chrome-helper"));
        assert!(!matches_app("cmd.exe", "cmd"));
        assert!(!matches_app("", ""));
    }

    #[test]
    fn explicit_browsers_resolve_only_to_known_install_paths() {
        for (browser, exe) in [
            (Browser::Chrome, "chrome.exe"),
            (Browser::Firefox, "firefox.exe"),
            (Browser::Edge, "msedge.exe"),
            (Browser::Brave, "brave.exe"),
        ] {
            let path = std::path::Path::new(install_path(browser).unwrap());
            assert!(path.ends_with(exe) && path.is_relative());
        }
        assert!(install_path(Browser::Safari).is_none());
    }
}
