//! Low-level callbacks only classify input ownership and the stop chord.
//! No character, key code or pointer history is recorded.
use anyhow::{Context, Result, ensure};
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::PCWSTR,
};

type Callback = Box<dyn Fn(crate::Input) + Send + Sync>;
static SINK: OnceLock<Callback> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST: AtomicU32 = AtomicU32::new(0);

fn last_input() -> Option<u32> {
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: cbSize describes a valid output object.
    unsafe { GetLastInputInfo(&mut input) }
        .as_bool()
        .then_some(input.dwTime)
}

pub fn monitoring_permission() -> bool {
    last_input().is_some()
}

fn now() -> u32 {
    // SAFETY: reads the system tick counter without arguments.
    unsafe { GetTickCount() }
}

pub fn idle_seconds() -> f64 {
    let latest = if ACTIVE.load(Ordering::Acquire) {
        LAST.load(Ordering::Acquire)
    } else {
        last_input().unwrap_or_else(now)
    };
    f64::from(now().wrapping_sub(latest)) / 1000.
}

fn activity(event: crate::Input) {
    LAST.store(now(), Ordering::Release);
    if std::panic::catch_unwind(|| {
        if let Some(cb) = SINK.get() {
            cb(event)
        }
    })
    .is_err()
    {
        ACTIVE.store(false, Ordering::Release);
    }
}

unsafe extern "system" fn keyboard(code: i32, msg: WPARAM, arg: LPARAM) -> LRESULT {
    // SAFETY: WH_KEYBOARD_LL passes a KBDLLHOOKSTRUCT on HC_ACTION.
    // Only modifier state at Escape is queried. Always forward the event.
    unsafe {
        if code == HC_ACTION as i32 && arg.0 != 0 {
            let k = &*(arg.0 as *const KBDLLHOOKSTRUCT);
            if k.flags.0 & LLKHF_INJECTED.0 == 0 || k.dwExtraInfo != *super::TAG {
                let stop = matches!(msg.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN)
                    && k.vkCode == VK_ESCAPE.0 as u32
                    && GetAsyncKeyState(VK_CONTROL.0.into()) < 0
                    && GetAsyncKeyState(VK_MENU.0.into()) < 0;
                activity(if stop {
                    crate::Input::Stop
                } else {
                    crate::Input::Other
                });
            }
        }
        CallNextHookEx(None, code, msg, arg)
    }
}

unsafe extern "system" fn mouse(code: i32, msg: WPARAM, arg: LPARAM) -> LRESULT {
    // SAFETY: WH_MOUSE_LL passes an MSLLHOOKSTRUCT on HC_ACTION.
    unsafe {
        if code == HC_ACTION as i32 && arg.0 != 0 {
            let mouse = &*(arg.0 as *const MSLLHOOKSTRUCT);
            if mouse.flags & LLMHF_INJECTED == 0 || mouse.dwExtraInfo != *super::TAG {
                use crate::Input;
                activity(match msg.0 as u32 {
                    WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Input::Mouse,
                    WM_LBUTTONDOWN | WM_LBUTTONUP => Input::Button {
                        index: 0,
                        down: msg.0 as u32 == WM_LBUTTONDOWN,
                    },
                    WM_RBUTTONDOWN | WM_RBUTTONUP => Input::Button {
                        index: 1,
                        down: msg.0 as u32 == WM_RBUTTONDOWN,
                    },
                    WM_MBUTTONDOWN | WM_MBUTTONUP => Input::Button {
                        index: 2,
                        down: msg.0 as u32 == WM_MBUTTONDOWN,
                    },
                    _ => Input::Other,
                });
            }
        }
        CallNextHookEx(None, code, msg, arg)
    }
}

pub(super) fn require_active() -> Result<()> {
    ensure!(
        ACTIVE.load(Ordering::Acquire),
        "Windows input monitor unavailable"
    );
    Ok(())
}

pub fn monitor(callback: impl Fn(crate::Input) + Send + Sync + 'static) -> Result<()> {
    ensure!(
        SINK.set(Box::new(callback)).is_ok(),
        "Input monitor already started"
    );
    let _ = *super::TAG;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("desktop input".into())
        .spawn(move || {
            // SAFETY: both callbacks have static lifetime. Low-level hooks
            // execute on this thread, whose message pump stays live until unhook.
            unsafe {
                let Ok(module) = GetModuleHandleW(PCWSTR::null()) else {
                    return;
                };
                let Ok(keys) =
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(module.into()), 0)
                else {
                    return;
                };
                let Ok(pointer) =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(module.into()), 0)
                else {
                    let _ = UnhookWindowsHookEx(keys);
                    return;
                };
                LAST.store(last_input().unwrap_or_else(now), Ordering::Release);
                ACTIVE.store(true, Ordering::Release);
                if tx.send(()).is_ok() {
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                ACTIVE.store(false, Ordering::Release);
                activity(crate::Input::Other);
                let _ = UnhookWindowsHookEx(pointer);
                let _ = UnhookWindowsHookEx(keys);
            }
        })?;
    rx.recv_timeout(Duration::from_secs(3))
        .context("Failed to install Windows input monitor")?;
    require_active()
}
