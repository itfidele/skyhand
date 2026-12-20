mod activate;
mod monitor;
pub use activate::matches_app;

use anyhow::{Context, Result, bail, ensure};
pub use monitor::{idle_seconds, monitor, monitoring_permission};
use skyhand_core::{Action, Element, Observation, Policy};
use skyhand_perception::{Automation, uia_label, uia_role, uia_safe};
use std::sync::LazyLock;
use windows::{
    Win32::{
        Foundation::POINT,
        UI::{Accessibility::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::BSTR,
};

static TAG: LazyLock<usize> = LazyLock::new(|| rand::random::<u64>() as usize | 1);
type Gate<'a> = &'a dyn Fn() -> Result<()>;

fn keyboard(vk: VIRTUAL_KEY, scan: u16, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if scan != 0 {
        flags |= KEYEVENTF_UNICODE;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                dwExtraInfo: *TAG,
                time: 0,
            },
        },
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                dwExtraInfo: *TAG,
                time: 0,
            },
        },
    }
}

fn send(events: &[INPUT], check: Gate, before_pixel: Gate) -> Result<()> {
    // A chord must not inherit a modifier already held before the monitor started.
    for key in [
        VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
    ] {
        // SAFETY: the argument is a documented modifier or mouse button.
        ensure!(
            unsafe { GetAsyncKeyState(key.0.into()) } >= 0,
            "Release physical input first"
        );
    }
    before_pixel()?;
    check()?;
    // SAFETY: each discriminant matches its union member. Send complete down/up
    // pairs together, so another driver's input cannot interleave them.
    let count = unsafe { SendInput(events, size_of::<INPUT>() as i32) };
    ensure!(
        count as usize == events.len(),
        "Windows blocked or interrupted input"
    );
    Ok(())
}

fn shortcut(key: &str) -> Result<Vec<INPUT>> {
    let lower = key.to_ascii_lowercase();
    let mut parts = lower.split('+');
    let key = parts.next_back().context("Missing key")?;
    let mut chord = Vec::new();
    for modifier in parts {
        let code = match modifier {
            "ctrl" | "control" | "primary" | "cmd" | "command" => VK_CONTROL,
            "alt" | "opt" | "option" => VK_MENU,
            "shift" => VK_SHIFT,
            _ => bail!("Unsupported modifier"),
        };
        ensure!(!chord.contains(&code), "Duplicate modifier");
        chord.push(code);
    }
    let vk = match key {
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "space" => VK_SPACE,
        "delete" => VK_DELETE,
        "backspace" => VK_BACK,
        "esc" | "escape" => VK_ESCAPE,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() => {
            VIRTUAL_KEY(key.as_bytes()[0].to_ascii_uppercase().into())
        }
        _ => bail!("Unsupported keyboard key"),
    };
    chord.push(vk);
    Ok(chord
        .iter()
        .map(|k| keyboard(*k, 0, false))
        .chain(chord.iter().rev().map(|k| keyboard(*k, 0, true)))
        .collect())
}

fn hit(a: &Automation, point: POINT) -> Result<IUIAutomationElement> {
    a.verify()?;
    // SAFETY: Automation owns a live UIA connection on this COM apartment.
    let el = unsafe {
        ensure!(
            GetAncestor(WindowFromPoint(point), GA_ROOT) == a.hwnd,
            "Another window covers this control"
        );
        a.uia.ElementFromPoint(point)
    }?;
    uia_safe(&el, a.pid)?;
    Ok(el)
}

fn click(a: &Automation, target: &Element, check: Gate, before_pixel: Gate) -> Result<()> {
    let (x, y) = target.center();
    // SAFETY: system metric indices identify the primary display's dimensions.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    ensure!(
        (0..width).contains(&x) && (0..height).contains(&y),
        "Control outside primary display"
    );
    let point = POINT { x, y };
    let leaf = hit(a, point)?;
    let mut current = leaf.clone();
    // SAFETY: all interfaces are retained for these synchronous COM calls. An
    // invocation failure must never trigger another click.
    unsafe {
        let walker = a.uia.ControlViewWalker()?;
        let mut matched = false;
        for _ in 0..8 {
            uia_safe(&current, a.pid)?;
            if uia_role(&current)? == target.role && uia_label(&current)? == target.label {
                matched = true;
                break;
            }
            current = walker.GetParentElement(&current)?;
        }
        ensure!(
            matched && current.CurrentIsEnabled()?.as_bool(),
            "Control changed or disabled"
        );
        if let Ok(pattern) =
            current.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
        {
            a.verify()?;
            check()?;
            pattern.Invoke()?;
            return Ok(());
        }
        if let Ok(pattern) =
            current.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
        {
            a.verify()?;
            check()?;
            pattern.Toggle()?;
            return Ok(());
        }
        ensure!(
            a.uia.CompareElements(&leaf, &hit(a, point)?)?.as_bool(),
            "Pointer target changed"
        );
    }
    let normalize = |v: i32, extent: i32| (((2 * v as i64 + 1) * 32768) / extent as i64) as i32;
    send(
        &[
            mouse(
                normalize(x, width),
                normalize(y, height),
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
            ),
            mouse(0, 0, 0, MOUSEEVENTF_LEFTDOWN),
            mouse(0, 0, 0, MOUSEEVENTF_LEFTUP),
        ],
        check,
        before_pixel,
    )
}

fn type_text(
    a: &Automation,
    obs: &Observation,
    text: &str,
    check: Gate,
    before_pixel: Gate,
) -> Result<()> {
    let field = a.focused()?;
    let expected = obs
        .elements
        .iter()
        .find(|el| el.focused && !el.secure)
        .context("No verified input")?;
    ensure!(
        uia_role(&field)? == expected.role && uia_label(&field)? == expected.label,
        "Focused input changed"
    );
    // SAFETY: only a verified, non-password edit control may receive input.
    // Replacing the full UIA value is allowed only if the value is empty.
    unsafe {
        let kind = field.CurrentControlType()?;
        ensure!(
            (kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId)
                && field.CurrentIsEnabled()?.as_bool(),
            "An editable input is required"
        );
        if let Ok(pattern) =
            field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
        {
            ensure!(!pattern.CurrentIsReadOnly()?.as_bool(), "Read-only control");
            if pattern.CurrentValue()?.is_empty() {
                ensure!(
                    a.uia.CompareElements(&field, &a.focused()?)?.as_bool(),
                    "Input changed"
                );
                check()?;
                pattern.SetValue(&BSTR::from(text))?;
                return Ok(());
            }
        }
    }
    crate::each(text.chars(), |ch| {
        // SAFETY: compare live interfaces on this COM apartment before every
        // Unicode scalar. The entire surrogate pair goes in one input batch.
        ensure!(
            unsafe { a.uia.CompareElements(&field, &a.focused()?)? }.as_bool(),
            "Input changed"
        );
        let events = ch
            .encode_utf16(&mut [0; 2])
            .iter()
            .flat_map(|u| {
                [
                    keyboard(VIRTUAL_KEY(0), *u, false),
                    keyboard(VIRTUAL_KEY(0), *u, true),
                ]
            })
            .collect::<Vec<_>>();
        send(&events, check, before_pixel)
    })
}

pub(super) fn dispatch(
    action: &Action,
    obs: &Observation,
    check: Gate,
    before_pixel: Gate,
) -> Result<()> {
    let check = &|| {
        check()?;
        monitor::require_active()
    };
    check()?;
    if let Action::OpenApp { name } = action {
        return activate::activate(name, check);
    }
    if let Action::WebSearch { query } = action {
        return activate::browse(&crate::search_url(query), None, check);
    }
    if let Action::OpenSite { site, browser } = action {
        return activate::browse(site.url(), *browser, check);
    }
    let a = Automation::new(&Policy::default())?;
    ensure!(
        a.app == obs.app && a.title == obs.title,
        "Foreground window changed"
    );
    match action {
        Action::Click { id } => click(&a, obs.element(*id)?, check, before_pixel),
        Action::TypeText { text } => type_text(&a, obs, text, check, before_pixel),
        Action::Key { key } => {
            let events = shortcut(key)?;
            a.focused()?;
            send(&events, check, before_pixel)
        }
        Action::Scroll { dy } => {
            let mut pos = POINT::default();
            // SAFETY: GetCursorPos writes into this live output object.
            unsafe { GetCursorPos(&mut pos) }?;
            hit(&a, pos)?;
            send(&[mouse(0, 0, -*dy, MOUSEEVENTF_WHEEL)], check, before_pixel)
        }
        _ => bail!("Action is not a desktop mutation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_are_paired_and_limited() {
        assert_eq!(shortcut("primary+shift+t").unwrap().len(), 6);
        assert!(shortcut("ctrl+ctrl+a").is_err());
        assert!(shortcut("win+r").is_err());
    }
}
