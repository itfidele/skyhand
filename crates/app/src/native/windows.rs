use anyhow::{Result, ensure};
use skyhand_core::PRODUCT;
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicPtr, Ordering},
        mpsc,
    },
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, Registry::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

// The shell copies a HWND in its notification data. No worker dereferences it.
static WINDOW: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());
const TRAY: u32 = WM_APP + 71;
thread_local! {
    static SENDER: Cell<Option<mpsc::Sender<&'static str>>> = const { Cell::new(None) };
}

fn wide<const N: usize>(s: &str) -> [u16; N] {
    let mut out = [0; N];
    let mut i = 0;
    for ch in s.chars() {
        if i + ch.len_utf16() >= N {
            break;
        }
        i += ch.encode_utf16(&mut out[i..]).len();
    }
    out
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

fn choose(window: HWND) -> Option<&'static str> {
    let mut cursor = POINT::default();
    // SAFETY: invoked by the tray window on its owning UI thread. Menu labels
    // are static, and the popup is destroyed after selection or dismissal.
    unsafe {
        if GetCursorPos(&mut cursor) == 0 {
            return None;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        AppendMenuW(menu, MF_STRING, 1, w!("Open"));
        AppendMenuW(menu, MF_STRING, 2, w!("Stop all"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 3, w!("Quit"));
        SetForegroundWindow(window);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            0,
            window,
            null(),
        );
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        match selected {
            1 => Some("open"),
            2 => Some("stop"),
            3 => Some("quit"),
            _ => None,
        }
    }
}

unsafe extern "system" fn dispatch(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg != TRAY {
        // SAFETY: default processing receives the unmodified message arguments.
        return unsafe { DefWindowProcW(window, msg, w, l) };
    }
    let action = match l as u32 {
        WM_RBUTTONUP => choose(window),
        WM_LBUTTONUP => Some("open"),
        NIN_BALLOONUSERCLICK => Some("inbox"),
        _ => None,
    };
    if let Some(action) = action {
        let _ = SENDER.try_with(|slot| {
            if let Some(tx) = slot.take() {
                let _ = tx.send(action);
                slot.set(Some(tx));
            }
        });
    }
    0
}

pub struct Tray {
    window: HWND,
    icon: HICON,
    events: mpsc::Receiver<&'static str>,
    counts: Cell<Option<(usize, usize, usize)>>,
}

impl Drop for Tray {
    fn drop(&mut self) {
        WINDOW.store(null_mut(), Ordering::Release);
        let _ = SENDER.try_with(|slot| slot.set(None));
        // SAFETY: remove the icon before releasing its resources on this UI thread.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data(self.window));
            DestroyWindow(self.window);
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
        }
    }
}

fn cursor_icon() -> [u8; 1024] {
    let mut pixels = [0; 1024];
    for (y, row) in pixels.as_chunks_mut::<64>().0.iter_mut().enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (x as i32 - 3, y as i32 - 2);
            let arrow = x >= 0
                && y >= 0
                && ((y <= 10 && x <= y && x <= 9 && x + y <= 15)
                    || (y <= 12 && (0..=4).contains(&(y - 2 * x + 2))));
            pixel.copy_from_slice(if arrow {
                &[0x45, 0xff, 0xc7, 0xff]
            } else {
                &[0x25, 0x10, 0x06, 0xff]
            });
        }
    }
    pixels
}

pub fn install() -> Result<Tray> {
    let (tx, events) = mpsc::channel();
    ensure!(
        WINDOW.load(Ordering::Acquire).is_null(),
        "Tray already active"
    );
    // SAFETY: install from the GPUI UI thread. The hidden window forwards only
    // owned commands. The procedure and class name have static lifetime.
    unsafe {
        let instance = GetModuleHandleW(null());
        ensure!(!instance.is_null(), "No application module");
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: w!("com.nexttek.skyhand.tray"),
            lpfnWndProc: Some(dispatch),
            ..Default::default()
        };
        ensure!(RegisterClassW(&class) != 0, "Cannot register status window");
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        ensure!(!window.is_null(), "Cannot create status window");
        // 16 × 16 monochrome AND mask and 32-bit BGRA XOR data, copied by GDI.
        let icon = CreateIcon(
            instance,
            16,
            16,
            1,
            32,
            [0u8; 64].as_ptr(),
            cursor_icon().as_ptr(),
        );
        let tray = Tray {
            window,
            icon,
            events,
            counts: Cell::new(None),
        };
        ensure!(!icon.is_null(), "Cannot create tray glyph");
        let mut entry = data(window);
        entry.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        entry.uCallbackMessage = TRAY;
        entry.hIcon = icon;
        entry.szTip = wide(PRODUCT);
        ensure!(
            Shell_NotifyIconW(NIM_ADD, &entry) != 0,
            "Tray icon unavailable"
        );
        SENDER.with(|slot| slot.set(Some(tx)));
        WINDOW.store(window, Ordering::Release);
        tray.update(0, 0, 0);
        Ok(tray)
    }
}

impl Tray {
    pub fn poll(&self) -> Option<String> {
        self.events.try_recv().ok().map(String::from)
    }
    pub fn update(&self, running: usize, queued: usize, approval: usize) {
        let counts = Some((running, queued, approval));
        if self.counts.get() == counts {
            return;
        }
        let mut info = data(self.window);
        info.uFlags = NIF_TIP;
        info.szTip = wide(&format!(
            "{PRODUCT}\n{running} running · {queued} queued · {approval} awaiting approval"
        ));
        // SAFETY: the shell copies the tip before returning.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &info) } != 0 {
            self.counts.set(counts)
        }
    }
}

pub fn approve_notification(id: i64, updated: i64, detail: &str) -> Result<()> {
    let window = WINDOW.load(Ordering::Acquire);
    ensure!(
        !window.is_null() && id > 0 && updated > 0 && !detail.trim().is_empty(),
        "Approval notification unavailable"
    );
    // Balloons have one activation. Route it to the inbox for full details
    // and a revision-checked decision. A click never authorizes a mutation.
    let mut info = data(window);
    info.uFlags = NIF_INFO;
    info.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
    info.szInfoTitle = wide(&format!("{PRODUCT} · Approval required"));
    info.szInfo = wide(&format!("Review request {id} in Activity. {detail}"));
    // SAFETY: the shell copies this worker's data. The handle is only an ID.
    ensure!(
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &info) } != 0,
        "Notification failed"
    );
    Ok(())
}

/// The accent color chosen in Windows Settings, as 0xRRGGBB.
pub fn accent() -> Option<u32> {
    let mut color = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: reads one DWORD of the user's own theme into a buffer of that size.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut color).cast(),
            &mut size,
        )
    };
    // Stored as 0xAABBGGRR.
    (code == 0).then(|| color.swap_bytes() >> 8)
}

/// Settings shows the version here. Only macOS has a standard About panel.
pub fn about() {}
pub fn finish_menus() {}

pub fn extra_status() -> (bool, bool) {
    let mut mic = [0u16; 16];
    let mut size = size_of_val(&mic) as u32;
    let mut state = 0;
    // SAFETY: query only user-level desktop microphone consent and current
    // shell availability. Each output buffer is sized in bytes for RegGetValue.
    unsafe {
        let code = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(
                r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone\NonPackaged"
            ),
            w!("Value"),
            RRF_RT_REG_SZ,
            null_mut(),
            mic.as_mut_ptr().cast(),
            &mut size,
        );
        (
            code == 0 && mic == wide("Allow"),
            SHQueryUserNotificationState(&mut state) >= 0 && state == QUNS_ACCEPTS_NOTIFICATIONS,
        )
    }
}

pub fn permission(index: usize) -> Result<()> {
    let url = match index {
        0 => w!("ms-settings:privacy-graphicscaptureprogrammatic"),
        1 => w!("ms-settings:easeofaccess-display"),
        2 => w!("ms-settings:easeofaccess-keyboard"),
        3 => w!("ms-settings:privacy-microphone"),
        4 => w!("ms-settings:notifications"),
        _ => anyhow::bail!("Unknown permission"),
    };
    // SAFETY: fixed OS Settings URIs only. No shell-interpreted user text.
    let result =
        unsafe { ShellExecuteW(null_mut(), w!("open"), url, null(), null(), SW_SHOWNORMAL) };
    ensure!(result as isize > 32, "Cannot open Settings");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_labels_preserve_unicode() {
        assert_eq!(wide::<4>("a😀b"), [97, 0xd83d, 0xde00, 0]);
        assert_eq!(wide::<3>("a😀"), [97, 0, 0]);
    }
}
