use super::Gate;
use anyhow::{Result, bail, ensure};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM},
        System::{SystemInformation::GetSystemDirectoryW, Threading::*},
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::{BOOL, HSTRING, PWSTR, w},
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

/// Open an address that search_url() built, in the default browser.
pub(super) fn browse(url: &str, check: Gate) -> Result<()> {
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

pub(super) fn activate(name: &str, check: Gate) -> Result<()> {
    let name = name.trim().to_ascii_lowercase();
    let target = match name.strip_suffix(".exe").unwrap_or(&name) {
        "cmd" | "pwsh" | "powershell" | "code" | "windowsterminal" | "conhost" => {
            bail!("Command surfaces are blocked")
        }
        "calculator" => "calculatorapp",
        "file explorer" => "explorer",
        "microsoft edge" => "msedge",
        "google chrome" => "chrome",
        other => other,
    };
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
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            ensure!(SetForegroundWindow(hwnd).as_bool(), "Windows denied focus");
            return Ok(());
        }
    }
    // Never pass model text to a shell, executable search path or URI handler.
    let app = match target {
        "calculatorapp" | "calc" => "calc.exe",
        "notepad" => "notepad.exe",
        "paint" | "mspaint" => "mspaint.exe",
        "explorer" => "explorer.exe",
        _ => bail!("Open this app first to permit switching"),
    };
    let mut buf = [0; 1024];
    // SAFETY: windows-rs passes the actual capacity of this UTF-16 buffer.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    ensure!(len > 0 && len < buf.len(), "Cannot locate system directory");
    let mut base = std::path::PathBuf::from(String::from_utf16(&buf[..len])?);
    if app == "explorer.exe" {
        ensure!(base.pop(), "Cannot locate Windows directory");
    }
    check()?;
    let mut child = std::process::Command::new(base.join(app)).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
