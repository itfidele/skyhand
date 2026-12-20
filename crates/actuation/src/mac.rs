use anyhow::{Context, Result, bail, ensure};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFRetained, CFString, CGPoint};
use objc2_core_graphics::{
    CGError, CGEvent, CGEventField, CGEventFlags as Flags, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventType, CGMouseButton, CGPreflightPostEventAccess, CGScrollEventUnit,
    CGWarpMouseCursorPosition,
};
use skyhand_core::{Action, Element, Observation};
use skyhand_perception::{ax_attr, ax_bounds, ax_label, ax_secure, ax_text, ax_window, frontmost};
use std::{
    ptr::NonNull,
    time::{Duration, Instant},
};

mod monitor;
pub use monitor::{monitor, monitoring_permission};

const SOURCE_TAG: i64 = 0x534b5948414e44;
type Gate<'a> = &'a dyn Fn() -> Result<()>;

pub fn idle_seconds() -> f64 {
    // kCGAnyInputEventType includes pointer, keyboard and scrolling activity.
    CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::HIDSystemState,
        CGEventType(u32::MAX),
    )
}

fn live_app(obs: &Observation) -> Result<CFRetained<AXUIElement>> {
    let (pid, name) = frontmost()?;
    ensure!(obs.app == name, "Foreground application changed");
    // SAFETY: frontmost() validated this process ID. The handle is owned here.
    let app = unsafe { AXUIElement::new_application(pid) };
    // SAFETY: bounded positive timeout on this owned AX handle.
    unsafe { app.set_messaging_timeout(0.2) };
    let window = ax_window(&app).context("No focused window")?;
    ensure!(
        ax_text(&window, "AXTitle") == obs.title,
        "Focused window changed"
    );
    Ok(app)
}

fn focused(app: &AXUIElement) -> Result<CFRetained<AXUIElement>> {
    let el = ax_attr(app, "AXFocusedUIElement")
        .and_then(|v| v.downcast::<AXUIElement>().ok())
        .context("Cannot confirm focused input")?;
    ensure!(!ax_secure(&el), "Protected input");
    Ok(el)
}

fn post(event: &CGEvent) {
    CGEvent::set_integer_value_field(Some(event), CGEventField::EventSourceUserData, SOURCE_TAG);
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
}

fn gate(check: Gate, before_pixel: Gate) -> Result<()> {
    ensure!(CGPreflightPostEventAccess(), "Accessibility input denied");
    before_pixel()?;
    check()
}

fn shortcut(input: &str) -> Result<(u16, Flags)> {
    let lower = input.to_ascii_lowercase();
    let mut parts = lower.split('+');
    let key = parts.next_back().context("Missing key")?;
    let mut flags = Flags::empty();
    for modifier in parts {
        flags |= match modifier {
            "cmd" | "command" | "primary" | "meta" => Flags::MaskCommand,
            "ctrl" | "control" => Flags::MaskControl,
            "alt" | "option" | "opt" => Flags::MaskAlternate,
            "shift" => Flags::MaskShift,
            _ => bail!("Unknown modifier"),
        };
    }
    let code = match key {
        "return" | "enter" => 36,
        "tab" => 48,
        "space" => 49,
        "delete" | "backspace" => 51,
        "esc" | "escape" => 53,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "leftbracket" => 33,
        "rightbracket" => 30,
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_lowercase() => {
            // ANSI virtual key codes in alphabetic order.
            const LETTERS: [u16; 26] = [
                0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13,
                7, 16, 6,
            ];
            LETTERS[(key.as_bytes()[0] - b'a') as usize]
        }
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() => {
            const DIGITS: [u16; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
            DIGITS[(key.as_bytes()[0] - b'0') as usize]
        }
        _ => bail!("Unsupported keyboard key"),
    };
    Ok((code, flags))
}

fn key_pair(code: u16, flags: Flags, chars: &[u16], check: Gate, before_pixel: Gate) -> Result<()> {
    let down = CGEvent::new_keyboard_event(None, code, true).context("Cannot create key press")?;
    let up = CGEvent::new_keyboard_event(None, code, false).context("Cannot create key release")?;
    for event in [&down, &up] {
        CGEvent::set_flags(Some(event), flags);
        if !chars.is_empty() {
            // SAFETY: the event copies exactly the supplied slice of UTF-16 units.
            unsafe {
                CGEvent::keyboard_set_unicode_string(Some(event), chars.len() as _, chars.as_ptr())
            };
        }
    }
    gate(check, before_pixel)?;
    // Always release an already-pressed key, even when cancellation races us.
    post(&down);
    post(&up);
    Ok(())
}

fn type_text(obs: &Observation, text: &str, check: Gate, before_pixel: Gate) -> Result<()> {
    let app = live_app(obs)?;
    let field = focused(&app)?;
    let role = ax_text(&field, "AXRole");
    ensure!(
        matches!(
            role.as_str(),
            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField"
        ),
        "A focused text field is required"
    );
    // Prefer insertion at the selection. Replacing a full value is safe only
    // for an empty, readable field.
    for key in ["AXSelectedText", "AXValue"] {
        if key == "AXValue"
            && !ax_attr(&field, key)
                .and_then(|v| v.downcast::<CFString>().ok())
                .is_some_and(|s| s.to_string().is_empty())
        {
            continue;
        }
        let attr = CFString::from_str(key);
        let mut writable = 0;
        // SAFETY: writable is a live one-byte Boolean output.
        let status = unsafe { field.is_attribute_settable(&attr, NonNull::from(&mut writable)) };
        if status == AXError::Success && writable != 0 {
            ensure!(focused(&*live_app(obs)?)? == field, "Input changed");
            check()?;
            // SAFETY: AXSelectedText and text AXValue accept a retained CFString.
            let status = unsafe { field.set_attribute_value(&attr, &CFString::from_str(text)) };
            ensure!(status == AXError::Success, "AX write failed {status:?}");
            return Ok(());
        }
    }
    crate::each(text.chars(), |ch| {
        ensure!(focused(&*live_app(obs)?)? == field, "Input changed");
        key_pair(
            0,
            Flags::empty(),
            ch.encode_utf16(&mut [0; 2]),
            check,
            before_pixel,
        )
    })
}

fn hit_test(point: CGPoint) -> Result<CFRetained<AXUIElement>> {
    // SAFETY: no arguments. The returned system-wide handle is owned here.
    let system = unsafe { AXUIElement::new_system_wide() };
    let mut ptr = std::ptr::null();
    // SAFETY: the output slot is live for this synchronous call.
    let status = unsafe {
        system.copy_element_at_position(point.x as f32, point.y as f32, NonNull::from(&mut ptr))
    };
    ensure!(status == AXError::Success, "Cannot verify pointer target");
    let ptr = NonNull::new(ptr.cast_mut()).context("No hit target")?;
    // SAFETY: AX Copy returns a +1 reference to the caller.
    let hit = unsafe { CFRetained::from_raw(ptr) };
    let mut pid = 0;
    // SAFETY: pid is writable during the call.
    let status = unsafe { hit.pid(NonNull::from(&mut pid)) };
    ensure!(
        status == AXError::Success && pid == frontmost()?.0 && !ax_secure(&hit),
        "Unverified pointer target"
    );
    Ok(hit)
}

/// Generate a bounded path only between a live pointer and a verified control.
/// The callback is responsible for waiting, checking the previous position and
/// applying the new one. An interrupted path never jumps to its end.
fn glide(
    start: CGPoint,
    end: CGPoint,
    speed: f32,
    mut move_at: impl FnMut(Duration, CGPoint, CGPoint) -> Result<()>,
) -> Result<()> {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let distance = dx.hypot(dy);
    if distance < 0.5 {
        return Ok(());
    }
    let duration = (distance / 1800.).clamp(0.08, 0.42) / f64::from(speed);
    let frames = (duration * 60.).ceil() as u32;
    let mut previous = start;
    for i in 1..=frames {
        let t = f64::from(i) / f64::from(frames);
        let eased = t * t * (3. - 2. * t);
        let next = CGPoint::new(start.x + eased * dx, start.y + eased * dy);
        move_at(Duration::from_secs_f64(t * duration), previous, next)?;
        previous = next;
    }
    Ok(())
}

fn pointer() -> Result<CGPoint> {
    Ok(CGEvent::location(Some(
        &*CGEvent::new(None).context("No pointer")?,
    )))
}

fn released_at(expected: CGPoint) -> Result<()> {
    let state = CGEventSourceStateID::CombinedSessionState;
    ensure!(
        ![
            CGMouseButton::Left,
            CGMouseButton::Right,
            CGMouseButton::Center
        ]
        .iter()
        .any(|&button| CGEventSource::button_state(state, button)),
        "A mouse button is held"
    );
    let actual = pointer()?;
    ensure!(
        (actual.x - expected.x).abs() <= 1. && (actual.y - expected.y).abs() <= 1.,
        "Pointer moved during the approach"
    );
    Ok(())
}

fn click(
    obs: &Observation,
    el: &Element,
    check: Gate,
    before_pixel: Gate,
    speed: Option<f32>,
) -> Result<()> {
    let (x, y) = el.center();
    ensure!(
        (x as u32) < obs.width && (y as u32) < obs.height,
        "Offscreen control"
    );
    let point = CGPoint::new(x.into(), y.into());
    let hit = hit_test(point)?;
    let mut target = hit.clone();
    if el.role != "OCR" {
        // Hit tests can return a static-text child inside a button.
        let mut matched = false;
        for _ in 0..8 {
            ensure!(!ax_secure(&target), "Protected target");
            if ax_text(&target, "AXRole") == el.role && ax_label(&target) == el.label {
                matched = true;
                break;
            }
            let Some(parent) = ax_attr(&target, "AXParent").and_then(|v| v.downcast().ok()) else {
                break;
            };
            target = parent;
        }
        ensure!(matched, "Target changed. Refresh the tree.");
        live_app(obs)?;
        check()?;
        // SAFETY: target is a retained AXUIElement. AXPress is a valid action name.
        let result = unsafe { target.perform_action(&CFString::from_str("AXPress")) };
        match result {
            AXError::Success => return Ok(()),
            AXError::ActionUnsupported | AXError::NotImplemented => {}
            _ => bail!("AXPress failed {result:?}"),
        }
    }
    // OCR coordinates alone cannot establish that the same native control
    // remains under the destination throughout an animation.
    let pace = speed.filter(|_| el.role != "OCR");
    let verify = || -> Result<()> {
        check()?;
        ensure!(
            obs.window != 0 && skyhand_perception::front_window()? == obs.window,
            "Focused window changed"
        );
        ensure!(
            hit_test(point)? == hit
                && !ax_secure(&target)
                && ax_text(&target, "AXRole") == el.role
                && ax_label(&target) == el.label,
            "Pointer target changed"
        );
        let bounds = ax_bounds(&target).context("Control bounds unavailable")?;
        ensure!(
            (
                bounds.origin.x.round() as i32,
                bounds.origin.y.round() as i32,
                bounds.size.width.round() as u32,
                bounds.size.height.round() as u32
            ) == (el.x, el.y, el.w, el.h),
            "Control moved"
        );
        Ok(())
    };
    if let Some(speed) = pace {
        let start = pointer()?;
        ensure!(
            (0.0..f64::from(obs.width)).contains(&start.x)
                && (0.0..f64::from(obs.height)).contains(&start.y),
            "Move the pointer to the primary display"
        );
        let began = Instant::now();
        glide(start, point, speed, |due, previous, next| {
            std::thread::sleep(due.saturating_sub(began.elapsed()));
            verify()?;
            released_at(previous)?;
            ensure!(
                began.elapsed() < Duration::from_secs(3),
                "Pointer movement timed out"
            );
            gate(check, before_pixel)?;
            // Warping does not post mouse-move or drag events to apps under
            // the path. The user's mouse remains connected throughout.
            ensure!(
                CGWarpMouseCursorPosition(next) == CGError::Success,
                "Cannot move pointer"
            );
            Ok(())
        })?;
    }
    let down =
        CGEvent::new_mouse_event(None, CGEventType::LeftMouseDown, point, CGMouseButton::Left)
            .context("Cannot create mouse press")?;
    let up = CGEvent::new_mouse_event(None, CGEventType::LeftMouseUp, point, CGMouseButton::Left)
        .context("Cannot create mouse release")?;
    if pace.is_some() {
        verify()?;
        released_at(point)?;
    } else {
        ensure!(hit_test(point)? == hit, "Pointer target changed");
    }
    live_app(obs)?;
    gate(check, before_pixel)?;
    post(&down);
    post(&up);
    Ok(())
}

pub(crate) fn dispatch(
    action: &Action,
    obs: &Observation,
    check: Gate,
    before_pixel: Gate,
    speed: Option<f32>,
) -> Result<()> {
    let guarded = || {
        check()?;
        monitor::require_active()
    };
    let check: Gate = &guarded;
    check()?;
    match action {
        Action::OpenApp { name } => {
            check()?;
            let status = std::process::Command::new("/usr/bin/open")
                .arg("-a")
                .arg(name)
                .status()?;
            if status.success() {
                Ok(())
            } else {
                bail!(crate::Missing)
            }
        }
        Action::WebSearch { query } => {
            check()?;
            let status = std::process::Command::new("/usr/bin/open")
                .arg(crate::search_url(query))
                .status()?;
            ensure!(status.success(), "Could not open the web browser");
            Ok(())
        }
        Action::Click { id } => click(obs, obs.element(*id)?, check, before_pixel, speed),
        Action::TypeText { text } => type_text(obs, text, check, before_pixel),
        Action::Key { key } => {
            let (code, flags) = shortcut(key)?;
            focused(&*live_app(obs)?)?;
            key_pair(code, flags, &[], check, before_pixel)
        }
        Action::Scroll { dy } => {
            // Scroll over the focused window, never an unrelated background app.
            let app = live_app(obs)?;
            let pointer = CGEvent::location(Some(&*CGEvent::new(None).context("No pointer")?));
            if hit_test(pointer).is_err() {
                // The pointer is elsewhere, as it often is in voice control.
                let frame = ax_window(&app)
                    .and_then(|w| ax_bounds(&w))
                    .context("Window bounds unavailable")?;
                let center = CGPoint::new(
                    frame.origin.x + frame.size.width / 2.,
                    frame.origin.y + frame.size.height / 2.,
                );
                hit_test(center)?;
                gate(check, before_pixel)?;
                CGWarpMouseCursorPosition(center);
            }
            // An event takes its position from the pointer when it is created.
            let event =
                CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, -*dy, 0, 0)
                    .context("Cannot create scroll event")?;
            gate(check, before_pixel)?;
            post(&event);
            Ok(())
        }
        _ => bail!("Action is not a desktop mutation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_is_bounded_monotonic_and_interruptible() {
        let start = CGPoint::new(80., 640.);
        let end = CGPoint::new(930., 127.);
        let duration = |speed| {
            let mut last = start;
            let mut elapsed = Duration::ZERO;
            glide(start, end, speed, |due, prev, next| {
                assert_eq!(prev, last);
                assert!(next.x >= prev.x && next.x <= end.x);
                assert!(next.y <= prev.y && next.y >= end.y);
                assert!(due > elapsed && due - elapsed <= Duration::from_millis(17));
                last = next;
                elapsed = due;
                Ok(())
            })
            .unwrap();
            assert_eq!(last, end);
            elapsed
        };
        assert!(duration(0.5) > duration(2.));
        assert!(duration(0.25) < Duration::from_secs(2));
        let mut moves = Vec::new();
        let result = glide(start, end, 1., |_, _, position| {
            ensure!(moves.len() < 2, "Another driver took control");
            moves.push(position);
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(moves.len(), 2);
        assert!(!moves.contains(&end));
        glide(start, start, 1., |_, _, _| panic!("Already there")).unwrap();
    }

    #[test]
    fn shortcuts_are_constrained() {
        let (code, flags) = shortcut("cmd+shift+t").unwrap();
        assert_eq!(code, 17);
        assert!(flags.contains(Flags::MaskCommand | Flags::MaskShift));
        assert!(shortcut("hello+enter").is_err());
        assert!(shortcut("cmd+").is_err());
        for letter in 'a'..='z' {
            assert!(shortcut(&letter.to_string()).is_ok(), "{letter}");
        }
    }
}
