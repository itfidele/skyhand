use super::{Event, Input, Key, Modifiers, Sender, receive};
use anyhow::{Result, ensure};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

unsafe extern "system" fn keyboard(code: i32, msg: WPARAM, arg: LPARAM) -> LRESULT {
    // SAFETY: WH_KEYBOARD_LL supplies a live KBDLLHOOKSTRUCT for HC_ACTION.
    // Modifier state is only queried for potential shortcuts.
    unsafe {
        if code == HC_ACTION as i32 && arg != 0 {
            let event = &*(arg as *const KBDLLHOOKSTRUCT);
            let key = match event.vkCode as u16 {
                VK_SPACE => Key::Space,
                VK_H => Key::H,
                VK_J => Key::J,
                VK_ESCAPE => Key::Escape,
                _ => Key::Other,
            };
            let modifiers = if key == Key::Other {
                Modifiers::Other
            } else {
                let held = |vk: u16| GetAsyncKeyState(vk.into()) < 0;
                match (
                    held(VK_CONTROL),
                    held(VK_SHIFT),
                    held(VK_MENU) || held(VK_LWIN) || held(VK_RWIN),
                ) {
                    (false, false, false) => Modifiers::None,
                    (true, true, false) => Modifiers::ControlShift,
                    _ => Modifiers::Other,
                }
            };
            receive(Input {
                key,
                modifiers,
                down: matches!(msg as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
                repeat: false, // the shared recognizer requires a key-up
                injected: event.flags & LLKHF_INJECTED != 0,
            });
        }
        CallNextHookEx(null_mut(), code, msg, arg)
    }
}

pub(super) fn run(ready: &mut impl FnMut(), tx: &Sender<Event>) -> Result<()> {
    // SAFETY: the callback lives for the process lifetime. Low-level hooks
    // execute on this worker until it removes its hook at the end of the pump.
    unsafe {
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), GetModuleHandleW(null()), 0);
        ensure!(!hook.is_null(), "Cannot install keyboard hook");
        ready();
        let mut msg = MSG::default();
        while !tx.is_closed() && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(hook);
    }
    Ok(())
}
