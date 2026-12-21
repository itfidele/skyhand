use anyhow::{Context, Result, bail, ensure};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFBoolean, CFRange, CFRetained, CFString, CGPoint};
use objc2_core_graphics::{
    CGError, CGEvent, CGEventField, CGEventFlags as Flags, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventType, CGMouseButton, CGPreflightPostEventAccess, CGScrollEventUnit,
    CGWarpMouseCursorPosition,
};
use skyhand_core::{Action, Browser, Element, Observation};
use skyhand_perception::{
    ax_attr, ax_bounds, ax_input_key, ax_label, ax_secure, ax_text, ax_text_role, ax_window,
    frontmost,
};
use std::{
    process::{Command, ExitStatus},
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
        skyhand_perception::ax_window_key(pid, &window) == obs.window
            && ax_text(&window, "AXTitle") == obs.title,
        "Focused window changed"
    );
    Ok(app)
}

fn focused_if_present(app: &AXUIElement) -> Result<Option<CFRetained<AXUIElement>>> {
    let Some(value) = ax_attr(app, "AXFocusedUIElement") else {
        return Ok(None);
    };
    let el = value
        .downcast::<AXUIElement>()
        .ok()
        .context("Cannot confirm focused input")?;
    ensure!(!ax_secure(&el), "Protected input");
    Ok(Some(el))
}

fn focused(app: &AXUIElement) -> Result<CFRetained<AXUIElement>> {
    focused_if_present(app)?.context("Cannot confirm focused input")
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

fn observed_input(obs: &Observation) -> Result<(&Element, u64)> {
    let mut focused = obs.elements.iter().filter(|e| e.focused);
    let expected = focused
        .next()
        .context("Focus an editable text field first")?;
    ensure!(
        !obs.secure && !expected.secure && ax_text_role(&expected.role) && focused.next().is_none(),
        "Focus one unprotected text field first"
    );
    Ok((
        expected,
        obs.focused_control
            .context("Cannot verify which field will receive text. Focus it and continue.")?,
    ))
}

fn input_key(obs: &Observation, app: &AXUIElement, field: &AXUIElement) -> Result<u64> {
    let win = ax_window(app).context("No focused window")?;
    let (pid, _) = frontmost()?;
    ensure!(
        skyhand_perception::ax_window_key(pid, &win) == obs.window,
        "Focused window changed"
    );
    ax_input_key(pid, &win, field).context("Cannot verify an editable field in this window")
}

fn same_bounds(field: &AXUIElement, el: &Element) -> bool {
    ax_bounds(field).is_some_and(|rect| {
        (
            rect.origin.x.round() as i32,
            rect.origin.y.round() as i32,
            rect.size.width.round() as u32,
            rect.size.height.round() as u32,
        ) == (el.x, el.y, el.w, el.h)
    })
}

fn verified_input(obs: &Observation, initial: bool) -> Result<CFRetained<AXUIElement>> {
    let (expected, key) = observed_input(obs)?;
    let app = live_app(obs)?;
    let field = focused(&app)?;
    ensure!(
        input_key(obs, &app, &field)? == key
            && ax_text(&field, "AXRole") == expected.role
            && (!initial || (same_bounds(&field, expected) && ax_label(&field) == expected.label))
            && ax_attr(&app, "AXFocusedUIElement")
                .as_deref()
                .and_then(|el| el.downcast_ref::<AXUIElement>())
                == Some(&*field),
        "Input changed. Focus the intended field and continue."
    );
    Ok(field)
}

fn confirm_write(status: AXError, message: &'static str) -> Result<()> {
    // A failed AX write can have arrived before its response timed out.
    // Do not fall back to synthesized input or allow a model to replay it.
    if status != AXError::Success {
        return Err(anyhow::Error::msg(crate::Partial).context(message));
    }
    Ok(())
}

/// Only an explicit "unsupported" response permits a mouse fallback.
fn pressed(status: AXError) -> Result<bool> {
    if matches!(status, AXError::ActionUnsupported | AXError::NotImplemented) {
        return Ok(false);
    }
    confirm_write(
        status,
        "I couldn’t confirm the click. Check the app before trying again.",
    )?;
    Ok(true)
}

/// Accessibility selection offsets are UTF-16 units. Reject a stale range or
/// one that would split a surrogate pair before sending any input.
fn inserted_value(original: &str, selected: CFRange, text: &str) -> Option<String> {
    let start = usize::try_from(selected.location).ok()?;
    let end = start.checked_add(usize::try_from(selected.length).ok()?)?;
    let mut units: Vec<_> = original.encode_utf16().collect();
    if end > units.len() {
        return None;
    }
    units.splice(start..end, text.encode_utf16());
    String::from_utf16(&units).ok()
}

fn browser_value(field: &AXUIElement, text: &str) -> Result<String> {
    let original = ax_attr(field, "AXValue")
        .and_then(|v| v.downcast::<CFString>().ok())
        .context("Cannot verify the browser field's current text")?;
    if original.length() == 0 {
        return Ok(text.into());
    }
    let selection = ax_attr(field, "AXSelectedTextRange")
        .and_then(|v| v.downcast::<AXValue>().ok())
        .context("Cannot verify the browser field's selection")?;
    let mut range = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: the destination is a live CFRange of the requested type.
    let valid = unsafe { selection.value(AXValueType::CFRange, NonNull::from(&mut range).cast()) };
    ensure!(valid, "Cannot read the browser field's selection");
    inserted_value(&original.to_string(), range, text).context("The browser selection changed")
}

/// A browser can publish focus or a new value asynchronously. Only retry
/// the read. After dispatch, even an interruption must prevent replay.
fn confirm_browser_input(
    check: Gate,
    mut matches: impl FnMut() -> Result<bool>,
    mut pause: impl FnMut(),
) -> Result<()> {
    let start = Instant::now();
    for attempt in 0..=8 {
        if attempt != 0 {
            pause();
            if start.elapsed() >= Duration::from_millis(750) {
                break;
            }
        }
        match check().and_then(|_| matches()) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(_) => break,
        }
    }
    Err(anyhow::Error::msg(crate::Partial).context(
        "Could not confirm the change in the browser. Check the field before trying again.",
    ))
}

fn type_text(obs: &Observation, text: &str, check: Gate, before_pixel: Gate) -> Result<()> {
    let field = verified_input(obs, true)?;
    // Browsers can acknowledge AXSelectedText or AXValue without delivering
    // the page's input events. Choose keys up front, never after an AX write.
    if Browser::parse(&obs.app).is_some() {
        let expected = browser_value(&field, text)?;
        type_keys(obs, &field, text, check, before_pixel)?;
        return confirm_browser_input(
            check,
            || skyhand_perception::focused_value_matches(obs, &expected),
            || std::thread::sleep(Duration::from_millis(25)),
        );
    }
    // Prefer insertion at the selection. Replacing a full value is safe only
    // for an empty, readable field.
    for key in ["AXSelectedText", "AXValue"] {
        let attr = CFString::from_str(key);
        let mut writable = 0;
        // SAFETY: writable is a live one-byte Boolean output.
        let status = unsafe { field.is_attribute_settable(&attr, NonNull::from(&mut writable)) };
        if status == AXError::Success && writable != 0 {
            ensure!(verified_input(obs, true)? == field, "Input changed");
            if key == "AXValue"
                && !ax_attr(&field, key)
                    .and_then(|v| v.downcast::<CFString>().ok())
                    .is_some_and(|s| s.to_string().is_empty())
            {
                continue;
            }
            check()?;
            // SAFETY: AXSelectedText and text AXValue accept a retained CFString.
            let status = unsafe { field.set_attribute_value(&attr, &CFString::from_str(text)) };
            return confirm_write(
                status,
                "Could not confirm whether the text was inserted. Check before trying again.",
            );
        }
    }
    type_keys(obs, &field, text, check, before_pixel)
}

fn type_keys(
    obs: &Observation,
    field: &AXUIElement,
    text: &str,
    check: Gate,
    before_pixel: Gate,
) -> Result<()> {
    let mut initial = true;
    crate::each(text.chars(), |ch| {
        ensure!(&*verified_input(obs, initial)? == field, "Input changed");
        key_pair(
            0,
            Flags::empty(),
            ch.encode_utf16(&mut [0; 2]),
            check,
            before_pixel,
        )?;
        initial = false;
        Ok(())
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

/// Preview the wheel location in desktop points. Dispatch resolves it again
/// at full precision after the overlay has appeared.
pub fn scroll_point(obs: &Observation) -> Result<(i32, i32)> {
    prepare_scroll(obs, |p| Ok((p.x.round() as i32, p.y.round() as i32)))
}

/// Prepare the preview or wheel event without sending input. Verify the hit
/// and foreground window again before returning it to the caller.
fn prepare_scroll<T>(obs: &Observation, prepare: impl FnOnce(CGPoint) -> Result<T>) -> Result<T> {
    ensure!(!obs.secure, "Protected input is active");
    let app = live_app(obs)?;
    let win = ax_window(&app).context("No focused window")?;
    let in_window = |point| {
        hit_test(point).is_ok_and(|hit| {
            hit == win
                || ax_attr(&hit, "AXWindow")
                    .as_deref()
                    .and_then(|w| w.downcast_ref::<AXUIElement>())
                    == Some(&*win)
        })
    };
    let mut point = pointer()?;
    if !in_window(point) {
        let frame = ax_bounds(&win).context("Window bounds unavailable")?;
        point = CGPoint::new(
            frame.origin.x + frame.size.width / 2.,
            frame.origin.y + frame.size.height / 2.,
        );
    }
    let result = prepare(point)?;
    ensure!(in_window(point), "Cannot verify the scroll target");
    live_app(obs)?;
    Ok(result)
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

fn resolve_hit(
    hit: &CFRetained<AXUIElement>,
    el: &Element,
) -> Result<Option<CFRetained<AXUIElement>>> {
    let mut target = hit.clone();
    if el.role == "OCR" {
        return Ok(Some(target));
    }
    // Hit tests can return a static-text child inside a button.
    for _ in 0..8 {
        ensure!(!ax_secure(&target), "Protected target");
        if ax_text(&target, "AXRole") == el.role && ax_label(&target) == el.label {
            return Ok(Some(target));
        }
        let Some(parent) = ax_attr(&target, "AXParent").and_then(|v| v.downcast().ok()) else {
            break;
        };
        target = parent;
    }
    Ok(None)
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
    let browser_field = el.is_text_field() && Browser::parse(&obs.app).is_some();
    let mut hit = hit_test(point)?;
    let mut resolved = resolve_hit(&hit, el)?;
    // Some browser hit tests initially return the page container while
    // resolving its child. Refresh the hit, never guess from coordinates.
    if browser_field && resolved.is_none() {
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(25));
            check()?;
            live_app(obs)?;
            hit = hit_test(point)?;
            resolved = resolve_hit(&hit, el)?;
            if resolved.is_some() {
                break;
            }
        }
    }
    let target = resolved.context("Target changed. Refresh the tree.")?;
    // SAFETY: this is the owned hit-test element. Its AX messaging timeout
    // is independent of the application handle created by live_app.
    unsafe { target.set_messaging_timeout(0.75) };
    let confirm_focus = || -> Result<()> {
        if !browser_field {
            return Ok(());
        }
        confirm_browser_input(
            check,
            || {
                let app = live_app(obs)?;
                // A browser can briefly expose no responder after a click.
                // Recheck the same window and target without clicking again.
                let Some(field) = focused_if_present(&app)? else {
                    return Ok(false);
                };
                Ok(field == target
                    && same_bounds(&field, el)
                    && input_key(obs, &app, &field).is_ok())
            },
            || std::thread::sleep(Duration::from_millis(25)),
        )
    };
    if el.role != "OCR" {
        let app = live_app(obs)?;
        if ax_text_role(&el.role) {
            // AXPress on a search field can submit the form. Ask only for
            // focus, or click the verified field if AXFocused is read-only.
            input_key(obs, &app, &target)?;
            ensure!(same_bounds(&target, el), "Field moved");
            let attr = CFString::from_str("AXFocused");
            let mut writable = 0;
            // SAFETY: writable is a live Boolean output.
            let status =
                unsafe { target.is_attribute_settable(&attr, NonNull::from(&mut writable)) };
            if status == AXError::Success && writable != 0 {
                check()?;
                // SAFETY: AXFocused accepts a Core Foundation boolean.
                let result = unsafe { target.set_attribute_value(&attr, CFBoolean::new(true)) };
                confirm_write(
                    result,
                    "I couldn’t confirm focus. Check the field before trying again.",
                )?;
                return confirm_focus();
            }
            ensure!(
                matches!(
                    status,
                    AXError::Success | AXError::AttributeUnsupported | AXError::NotImplemented
                ),
                "Could not verify field focus"
            );
        } else {
            check()?;
            // SAFETY: target is a retained AXUIElement. AXPress is a valid action name.
            let result = unsafe { target.perform_action(&CFString::from_str("AXPress")) };
            if pressed(result)? {
                return Ok(());
            }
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
        ensure!(same_bounds(&target, el), "Control moved");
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
    if pace.is_some() || ax_text_role(&el.role) {
        verify()?;
        if pace.is_some() {
            released_at(point)?;
        }
    } else {
        ensure!(hit_test(point)? == hit, "Pointer target changed");
    }
    let app = live_app(obs)?;
    if ax_text_role(&el.role) {
        input_key(obs, &app, &target)?;
    }
    gate(check, before_pixel)?;
    post(&down);
    post(&up);
    confirm_focus()
}

fn bundle(browser: Browser) -> &'static str {
    match browser {
        Browser::Chrome => "com.google.Chrome",
        Browser::Safari => "com.apple.Safari",
        Browser::Firefox => "org.mozilla.firefox",
        Browser::Edge => "com.microsoft.edgemac",
        Browser::Brave => "com.brave.Browser",
    }
}

pub fn matches_app(requested: &str, observed: &str) -> bool {
    let requested = requested.trim();
    let name = Browser::parse(requested)
        .map(Browser::name)
        .unwrap_or(requested);
    !name.is_empty() && name.eq_ignore_ascii_case(observed)
}

// Only fixed bundle IDs may override the user's default HTTPS handler.
// Never forward the user's words to Launch Services as a URL or option.
fn browser_command(browser: Option<Browser>, url: &str) -> Command {
    let mut command = Command::new("/usr/bin/open");
    if let Some(browser) = browser {
        command.args(["-b", bundle(browser)]);
    }
    command.arg(url);
    command
}

// Do not preserve a post-dispatch Held marker. It means the request was
// never sent and the session could otherwise repeat an already-opened URL.
fn uncertain_launch() -> anyhow::Error {
    anyhow::Error::msg(crate::Partial)
        .context("Could not confirm the launch. Check the active app before trying again.")
}

/// Briefly wait for the requested app, allowing for the previous app, Skyhand
/// or no front process during the handoff. Never issue a second activation.
fn settle_launch(
    name: &str,
    pid: Option<i32>,
    check: Gate,
    mut read: impl FnMut() -> Result<(i32, String)>,
    mut pause: impl FnMut(),
) -> Result<()> {
    for _ in 0..40 {
        // A hold after dispatch cannot mean that the caller can safely retry.
        check().map_err(|_| uncertain_launch())?;
        if let Ok((active, app)) = read()
            && pid.is_none_or(|expected| expected == active)
            && matches_app(name, &app)
        {
            return Ok(());
        }
        pause();
    }
    if pid.is_some() || check().is_err() {
        return Err(uncertain_launch());
    }
    // Launch Services accepted a new launch. Slow startups are common, and
    // subsequent input must confirm the new app from a fresh observation.
    Ok(())
}

fn launch(name: &str, check: Gate) -> Result<()> {
    let browser = Browser::parse(name).filter(|b| b.name().eq_ignore_ascii_case(name.trim()));
    let pid = skyhand_perception::activate_existing(name, browser.map(bundle), check)?;
    if pid.is_none() {
        let mut command = Command::new("/usr/bin/open");
        if let Some(browser) = browser {
            command.args(["-b", bundle(browser)]);
        } else {
            command.args(["-a", name]);
        }
        if !open(&mut command, check)?.success() {
            if let Some(browser) = browser {
                bail!(
                    "Could not open {}. Check that it is installed.",
                    browser.name()
                )
            }
            bail!(crate::Missing)
        }
    }
    settle_launch(name, pid, check, frontmost, || {
        std::thread::sleep(Duration::from_millis(25))
    })
}

fn launch_status(
    status: std::io::Result<Option<ExitStatus>>,
    elapsed: Duration,
    check: Gate,
) -> Result<Option<ExitStatus>> {
    match status {
        Ok(Some(status)) if status.code().is_some() => Ok(Some(status)),
        Ok(None) if elapsed < Duration::from_secs(8) && check().is_ok() => Ok(None),
        _ => Err(uncertain_launch()),
    }
}

// Wait for the short-lived Launch Services helper, never for the browser
// itself. Once dispatched, an interrupted request must not be retried.
fn open(command: &mut Command, check: Gate) -> Result<ExitStatus> {
    check()?;
    let mut child = command.spawn()?;
    let started = Instant::now();
    loop {
        match launch_status(child.try_wait(), started.elapsed(), check) {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    }
}

/// Explicit foreground browser handoff. This path can only open a
/// canonical browser or a built-in HTTPS destination. It cannot synthesize
/// mouse/keyboard input, enter text, or run arbitrary applications.
pub fn handoff_browser(action: &Action, check: &dyn Fn() -> Result<()>) -> Result<()> {
    check()?;
    match action {
        Action::OpenApp { name } if Browser::parse(name).is_some_and(|b| b.name() == name) => {
            launch(name, check)
        }
        Action::OpenSite { .. } => {
            let (url, browser) = crate::browser_destination(action)?;
            let status = open(&mut browser_command(browser, &url), check)?;
            ensure!(
                status.success(),
                "Could not open {}. Check that it is installed.",
                browser.map_or("the default browser", Browser::name)
            );
            Ok(())
        }
        _ => bail!("Expected a direct browser request"),
    }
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
        Action::OpenApp { name } => launch(name, check),
        Action::OpenSite { .. } => handoff_browser(action, check),
        Action::WebSearch { .. } => {
            let (url, browser) = crate::browser_destination(action)?;
            let status = open(&mut browser_command(browser, &url), check)?;
            ensure!(status.success(), "Could not open the web browser");
            Ok(())
        }
        Action::Click { id } => click(obs, obs.element(*id)?, check, before_pixel, speed),
        Action::TypeText { text } => type_text(obs, text, check, before_pixel),
        Action::Key { key } => {
            let (code, flags) = shortcut(key)?;
            focused(&*live_app(obs)?)?;
            if key == "cmd+w" && obs.app == "System Settings" {
                // Recheck the named window at the final input gate, after
                // the user may have spent time reviewing this exact shortcut.
                let verify = || {
                    check()?;
                    skyhand_perception::verify_settings_window(obs)?;
                    check()
                };
                return key_pair(code, flags, &[], &verify, before_pixel);
            }
            key_pair(code, flags, &[], check, before_pixel)
        }
        Action::Scroll { dy } => {
            // Set the wheel event's position without moving the user's cursor.
            let event = prepare_scroll(obs, |point| {
                let event =
                    CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, -*dy, 0, 0)
                        .context("Cannot create scroll event")?;
                CGEvent::set_location(Some(&event), point);
                Ok(event)
            })?;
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
    fn protected_scroll_preview_fails_before_desktop_access() {
        let obs = Observation {
            secure: true,
            ..Default::default()
        };
        assert_eq!(
            scroll_point(&obs).unwrap_err().to_string(),
            "Protected input is active"
        );
    }

    #[test]
    fn browser_handoff_rejects_non_browser_input_and_checks_stop() {
        for action in [
            Action::OpenApp {
                name: "TextEdit".into(),
            },
            Action::TypeText {
                text: "hello".into(),
            },
            Action::Click { id: 1 },
        ] {
            assert!(
                handoff_browser(&action, &|| Ok(()))
                    .unwrap_err()
                    .to_string()
                    .contains("browser")
            );
        }
        assert_eq!(
            handoff_browser(
                &Action::OpenApp {
                    name: "Google Chrome".into()
                },
                &|| bail!("stop")
            )
            .unwrap_err()
            .to_string(),
            "stop"
        );
    }

    #[test]
    fn launch_waits_for_the_expected_process_without_reissuing_input() {
        let mut sequence = [
            Ok((9, "Notes".into())),
            Err(anyhow::anyhow!("No active app")),
            Ok((8, "Google Chrome".into())),
            Ok((7, "Google Chrome".into())),
        ]
        .into_iter();
        let mut pauses = 0;
        settle_launch(
            "Google Chrome",
            Some(7),
            &|| Ok(()),
            || sequence.next().unwrap(),
            || pauses += 1,
        )
        .unwrap();
        assert_eq!(pauses, 3);
        assert!(
            settle_launch(
                "Notes",
                Some(7),
                &|| Ok(()),
                || Ok((9, "Notes".into())),
                || {}
            )
            .unwrap_err()
            .is::<crate::Partial>()
        );
        let result = settle_launch(
            "Notes",
            Some(7),
            &|| bail!(skyhand_core::safety::Held),
            || panic!("cancelled launch"),
            || panic!("cancelled launch"),
        );
        let error = result.unwrap_err();
        assert!(error.is::<crate::Partial>() && !error.is::<skyhand_core::safety::Held>());
        assert!(matches_app("Chrome", "Google Chrome"));
        assert!(!matches_app("Notes", "Notes Helper"));
        assert!(!matches_app("", ""));
    }

    #[test]
    fn launch_interruptions_after_spawn_do_not_signal_a_safe_retry() {
        use std::os::unix::process::ExitStatusExt;
        let held = || bail!(skyhand_core::safety::Held);
        for result in [
            launch_status(Ok(None), Duration::ZERO, &held),
            launch_status(Ok(None), Duration::from_secs(8), &|| Ok(())),
            launch_status(
                Err(std::io::Error::other("lost helper")),
                Duration::ZERO,
                &|| Ok(()),
            ),
            launch_status(
                Ok(Some(ExitStatus::from_raw(9))),
                Duration::ZERO,
                &|| Ok(()),
            ),
        ] {
            let error = result.unwrap_err();
            assert!(error.is::<crate::Partial>() && !error.is::<skyhand_core::safety::Held>());
        }
        let complete = launch_status(Ok(Some(ExitStatus::from_raw(0))), Duration::ZERO, &held);
        assert!(complete.unwrap().unwrap().success());
        // A hold before spawning remains safe to retry. The command is
        // intentionally nonexistent and must never be reached.
        let before = open(&mut Command::new(""), &held).unwrap_err();
        assert!(before.is::<skyhand_core::safety::Held>() && !before.is::<crate::Partial>());
    }

    #[test]
    fn typing_requires_one_verified_native_field_before_any_io() {
        let field = Element {
            role: "AXTextArea".into(),
            focused: true,
            ..Default::default()
        };
        let mut obs = Observation {
            elements: vec![field.clone()],
            ..Default::default()
        };
        assert!(observed_input(&obs).is_err());
        obs.focused_control = Some(93);
        assert_eq!(observed_input(&obs).unwrap(), (&field, 93));
        obs.elements.push(field);
        assert!(observed_input(&obs).is_err());
        obs.elements.pop();
        obs.elements[0].secure = true;
        assert!(observed_input(&obs).is_err());
        obs.elements[0].secure = false;
        obs.elements[0].role = "AXWebArea".into();
        assert!(observed_input(&obs).is_err());
    }

    #[test]
    fn an_ambiguous_write_is_never_safe_to_repeat() {
        assert!(confirm_write(AXError::Success, "write failed").is_ok());
        assert!(
            confirm_write(AXError::CannotComplete, "write failed")
                .unwrap_err()
                .is::<crate::Partial>()
        );
    }

    #[test]
    fn only_an_unsupported_press_permits_mouse_fallback() {
        assert!(pressed(AXError::Success).unwrap());
        assert!(!pressed(AXError::NotImplemented).unwrap());
        assert!(!pressed(AXError::ActionUnsupported).unwrap());
        for status in [AXError::CannotComplete, AXError::InvalidUIElement] {
            let error = pressed(status).unwrap_err();
            assert!(error.is::<crate::Partial>());
            assert!(error.to_string().contains("Check the app"));
        }
    }

    #[test]
    fn browser_value_includes_the_selection_and_preserves_surrounding_text() {
        let insert = |s, location, length| inserted_value(s, CFRange { location, length }, "Mars");
        assert_eq!(insert("", 0, 0).as_deref(), Some("Mars"));
        assert_eq!(insert("🛰 Venus ", 3, 5).as_deref(), Some("🛰 Mars "));
        assert_eq!(
            insert("NASA  moons", 5, 0).as_deref(),
            Some("NASA Mars moons")
        );
        for (start, count) in [(-1, 0), (0, -1), (1, 0), (2, 2)] {
            assert_eq!(insert("🛰", start, count), None);
        }
    }

    #[test]
    fn browser_input_waits_for_readback_but_never_replays_missing_or_changed_text() {
        let mut reads = [false, false, true].into_iter();
        let mut pauses = 0;
        confirm_browser_input(&|| Ok(()), || Ok(reads.next().unwrap()), || pauses += 1).unwrap();
        assert_eq!(pauses, 2);
        let missing = confirm_browser_input(&|| Ok(()), || Ok(false), || {}).unwrap_err();
        assert!(missing.is::<crate::Partial>());
        let changed =
            confirm_browser_input(&|| Ok(()), || bail!("Focus changed"), || panic!()).unwrap_err();
        assert!(changed.is::<crate::Partial>());
        let held = confirm_browser_input(
            &|| bail!(skyhand_core::safety::Held),
            || panic!(),
            || panic!(),
        )
        .unwrap_err();
        assert!(held.is::<crate::Partial>() && !held.is::<skyhand_core::safety::Held>());
    }

    #[test]
    fn websites_use_one_fixed_url_and_only_an_explicit_browser_override() {
        let google = skyhand_core::Site::Google.url();
        let command = browser_command(None, google);
        assert_eq!(command.get_program(), "/usr/bin/open");
        assert_eq!(command.get_args().collect::<Vec<_>>(), [google]);
        let command = browser_command(Some(Browser::Chrome), google);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-b", "com.google.Chrome", google]
        );
        let news = skyhand_core::Site::GoogleNews.url();
        let command = browser_command(Some(Browser::Safari), news);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-b", "com.apple.Safari", news]
        );
    }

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
        let (code, flags) = shortcut("cmd+w").unwrap();
        assert_eq!(code, 13);
        assert_eq!(flags, Flags::MaskCommand);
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
