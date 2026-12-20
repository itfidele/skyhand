mod capture;
mod vision;
use std::ptr::NonNull;

use anyhow::{Context, Result, ensure};
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication,
};
use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize, Type,
};
use objc2_core_graphics::{
    CGDisplayBounds, CGMainDisplayID, CGPreflightScreenCaptureAccess, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowLayer, kCGWindowOwnerPID,
};
use skyhand_core::{Element, Observation, Policy};

pub fn permissions() -> (bool, bool) {
    // SAFETY: AXIsProcessTrusted has no preconditions and does not prompt.
    (CGPreflightScreenCaptureAccess(), unsafe {
        AXIsProcessTrusted()
    })
}

/// Keep a helper process out of the Dock. Every Skyhand executable is in the app
/// bundle, so macOS shows a second Skyhand icon once a helper uses the window
/// server. Never call this in the app itself.
pub fn background() {
    use objc2_application_services::{
        TransformProcessType, kCurrentProcess, kProcessTransformToUIElementApplication,
    };
    let current = [0, kCurrentProcess];
    // SAFETY: a process serial number is two 32-bit integers, high half first,
    // and `current` outlives the call. Without a window server this only
    // returns an error, and then there is no Dock either.
    let _ = unsafe {
        TransformProcessType(
            current.as_ptr().cast(),
            kProcessTransformToUIElementApplication,
        )
    };
}

fn running(pid: i32) -> Option<Retained<NSRunningApplication>> {
    (pid > 0)
        .then(|| NSRunningApplication::runningApplicationWithProcessIdentifier(pid))
        .flatten()
}

/// The app that receives keyboard input now. `NSWorkspace` only refreshes its
/// frontmost app on a main run loop. The background agent has none, so it would
/// report whichever app was in front when the agent started, usually Skyhand.
#[allow(deprecated)]
fn front() -> Result<Retained<NSRunningApplication>> {
    use objc2_application_services::{GetFrontProcess, GetProcessPID};
    let mut psn = std::mem::MaybeUninit::zeroed();
    let mut pid = 0;
    // SAFETY: both output slots stay valid until these synchronous calls return.
    // The process serial number is two integers, so zero is a valid value.
    let found = unsafe {
        GetFrontProcess(psn.as_mut_ptr()) == 0 && GetProcessPID(psn.as_ptr(), &mut pid) == 0
    };
    ensure!(found, "No active app");
    running(pid).context("No active app")
}

fn skyhand(app: &NSRunningApplication) -> bool {
    let lower = |s: Option<Retained<_>>| {
        s.map(|s: Retained<objc2_foundation::NSString>| s.to_string().to_ascii_lowercase())
            .unwrap_or_default()
    };
    app.processIdentifier() as u32 == std::process::id()
        || lower(app.localizedName()).starts_with("skyhand")
        || lower(app.bundleIdentifier()).contains("skyhand")
}

pub fn frontmost() -> Result<(i32, String)> {
    let app = front()?;
    ensure!(!skyhand(&app), "Switch to the app you want Skyhand to use");
    let name = app.localizedName().context("Unknown app")?.to_string();
    Ok((app.processIdentifier(), name))
}

/// The app that owns the topmost ordinary window, other than Skyhand.
fn behind() -> Option<Retained<NSRunningApplication>> {
    let windows = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )?;
    // SAFETY: the window list is a front-to-back array of CF dictionaries with
    // string keys. Each value is type checked before use.
    let windows = unsafe { windows.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    windows.iter().find_map(|window| {
        let number = |key: &CFString| window.get(key)?.downcast_ref::<CFNumber>()?.as_i32();
        // SAFETY: system-provided immutable keys, valid for process lifetime.
        let (layer, owner) = unsafe { (kCGWindowLayer, kCGWindowOwnerPID) };
        if number(layer)? != 0 {
            return None;
        }
        running(number(owner)?).filter(|app| {
            app.activationPolicy() == NSApplicationActivationPolicy::Regular && !skyhand(app)
        })
    })
}

/// Get ready to read a window. Returns false if no app has a window to read.
/// `switch` lets a task that starts from Skyhand continue in the app behind it.
/// This changes the active app but never sends input.
pub fn prepare(switch: bool) -> Result<bool> {
    autoreleasepool(|_| {
        let app = front()?;
        if !skyhand(&app) {
            // SAFETY: the PID belongs to a running app.
            let ax = unsafe { AXUIElement::new_application(app.processIdentifier()) };
            // SAFETY: a positive bounded timeout on this owned handle.
            unsafe { ax.set_messaging_timeout(0.2) };
            let windows = ax_attr(&ax, "AXWindows").and_then(|v| v.downcast::<CFArray>().ok());
            // Only an empty list means no window. If the app does not answer,
            // observe() explains which permission is missing.
            return Ok(windows.is_none_or(|w| !w.is_empty()) || ax_window(&ax).is_some());
        }
        let Some(next) = behind() else {
            return Ok(false);
        };
        if switch {
            let pid = next.processIdentifier();
            next.activateWithOptions(NSApplicationActivationOptions::empty());
            for _ in 0..40 {
                if front().is_ok_and(|app| app.processIdentifier() == pid) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        Ok(true)
    })
}

pub fn ax_attr(el: &AXUIElement, key: &str) -> Option<CFRetained<CFType>> {
    let mut value = std::ptr::null();
    // SAFETY: the output slot is valid until this synchronous call returns.
    let status =
        unsafe { el.copy_attribute_value(&CFString::from_str(key), NonNull::from(&mut value)) };
    if status != AXError::Success {
        return None;
    }
    // SAFETY: the AX Copy rule transfers a +1 reference for non-null results.
    Some(unsafe { CFRetained::from_raw(NonNull::new(value.cast_mut())?) })
}

pub fn ax_text(el: &AXUIElement, key: &str) -> String {
    let Some(v) = ax_attr(el, key) else {
        return String::new();
    };
    if let Some(s) = v.downcast_ref::<CFString>() {
        s.to_string().trim().chars().take(180).collect()
    } else if let Some(b) = v.downcast_ref::<CFBoolean>() {
        b.as_bool().to_string()
    } else if let Some(n) = v.downcast_ref::<CFNumber>().and_then(|n| n.as_f64()) {
        n.to_string()
    } else {
        String::new()
    }
}

pub fn ax_secure(el: &AXUIElement) -> bool {
    let role = ax_text(el, "AXRole");
    role.is_empty() || is_secure(el, &role)
}

fn is_secure(el: &AXUIElement, role: &str) -> bool {
    if role.contains("Secure") || ax_text(el, "AXSubrole").contains("Secure") {
        return true;
    }
    role.contains("Text")
        && [
            "AXTitle",
            "AXDescription",
            "AXPlaceholderValue",
            "AXIdentifier",
        ]
        .into_iter()
        .any(|a| {
            let field = ax_text(el, a).to_lowercase();
            [
                "password",
                "passcode",
                "passphrase",
                "security code",
                "securetext",
            ]
            .iter()
            .any(|s| field.contains(s))
        })
}

pub fn ax_label(el: &AXUIElement) -> String {
    if ax_secure(el) {
        return String::new();
    }
    label(el, &ax_text(el, "AXRole"))
}

fn label(el: &AXUIElement, role: &str) -> String {
    let name = ["AXTitle", "AXDescription", "AXPlaceholderValue"]
        .into_iter()
        .map(|a| ax_text(el, a))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let value = if matches!(
        role,
        "AXStaticText"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXSwitch"
            | "AXSlider"
            | "AXPopUpButton"
            | "AXTextField"
            | "AXComboBox"
            | "AXTextArea"
            | "AXValueIndicator"
    ) {
        ax_text(el, "AXValue")
    } else {
        String::new()
    };
    if name.is_empty() {
        value
    } else if value.is_empty() || name == value {
        name
    } else {
        format!("{name} [{value}]")
    }
}

pub fn ax_window(app: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    ["AXFocusedWindow", "AXMainWindow"]
        .into_iter()
        .find_map(|key| ax_attr(app, key)?.downcast().ok())
}

pub fn ax_bounds(el: &AXUIElement) -> Option<CGRect> {
    let pos = ax_attr(el, "AXPosition")?.downcast::<AXValue>().ok()?;
    let size = ax_attr(el, "AXSize")?.downcast::<AXValue>().ok()?;
    let (mut p, mut s) = (CGPoint::default(), CGSize::default());
    // SAFETY: each destination matches the AXValue type supplied to the getter.
    let valid = unsafe {
        pos.value(AXValueType::CGPoint, NonNull::from(&mut p).cast())
            && size.value(AXValueType::CGSize, NonNull::from(&mut s).cast())
    };
    (valid && p.x.is_finite() && p.y.is_finite() && s.width > 0. && s.height > 0.)
        .then_some(CGRect::new(p, s))
}

fn tree(root: &AXUIElement, obs: &mut Observation) {
    let mut queue = std::collections::VecDeque::new();
    let mut current = Some(root.retain());
    let mut visited = 0;
    while let Some(node) = current {
        visited += 1;
        if visited > 640 || obs.elements.len() >= 180 {
            obs.partial = true;
            break;
        }
        let role = ax_text(&node, "AXRole");
        if !role.is_empty() {
            let secure = is_secure(&node, &role);
            let focused = ax_text(&node, "AXFocused") == "true";
            if secure && focused {
                obs.secure = true;
            }
            if let Some(rect) = ax_bounds(&node) {
                let label = if secure {
                    String::new()
                } else {
                    label(&node, &role)
                };
                if focused
                    || secure
                    || !label.is_empty()
                    || matches!(
                        role.as_str(),
                        "AXButton" | "AXTextField" | "AXTextArea" | "AXCheckBox" | "AXRadioButton"
                    )
                {
                    obs.elements.push(Element {
                        id: obs.elements.len() as u32 + 1,
                        role,
                        label,
                        x: rect.origin.x.round() as i32,
                        y: rect.origin.y.round() as i32,
                        w: rect.size.width.round() as u32,
                        h: rect.size.height.round() as u32,
                        focused,
                        secure,
                    });
                }
            }
            if !secure
                && let Some(children) =
                    ax_attr(&node, "AXChildren").and_then(|a| a.downcast::<CFArray>().ok())
            {
                // SAFETY: AXChildren is a CF array of CF objects. Each element
                // is type checked before using any AXUIElement methods.
                let children = unsafe { children.cast_unchecked::<CFType>() };
                obs.partial |= children.len() > 640 - queue.len();
                queue.extend(
                    children
                        .iter()
                        .take(640 - queue.len())
                        .filter_map(|v| v.downcast::<AXUIElement>().ok()),
                );
            }
        }
        current = queue.pop_front();
    }
}

pub fn observe(pixels: bool, policy: &Policy) -> Result<Observation> {
    autoreleasepool(|_| {
        let (pid, app) = frontmost()?;
        ensure!(policy.allows(&app, ""), "This app is protected");
        // SAFETY: the frontmost process has a valid positive PID. A process
        // exiting during observation yields an AX error and no window.
        let ax = unsafe { AXUIElement::new_application(pid) };
        // SAFETY: configure only this handle, with a positive bounded timeout.
        unsafe {
            ax.set_messaging_timeout(0.2);
        }
        let win = ax_window(&ax)
            .context("Cannot read the focused window. Check Accessibility permission.")?;
        let title = ax_text(&win, "AXTitle");
        ensure!(policy.allows(&app, &title), "This window is protected");
        let focus =
            ax_attr(&ax, "AXFocusedUIElement").and_then(|v| v.downcast::<AXUIElement>().ok());
        let secure = focus.as_deref().is_some_and(ax_secure);
        let display = CGDisplayBounds(CGMainDisplayID());
        let mut obs = Observation {
            app,
            title,
            secure,
            width: display.size.width as u32,
            height: display.size.height as u32,
            ..Default::default()
        };
        tree(&win, &mut obs);
        if pixels {
            ensure!(
                !obs.secure && !obs.elements.iter().any(|e| e.secure),
                "Secure field in this window. Capture denied."
            );
            let frame = ax_bounds(&win).context("Window bounds unavailable")?;
            let (w, h) = crate::compact_size(obs.width, obs.height);
            let image = capture::capture(pid, frame, &obs.title, w, h)?;
            if obs.elements.iter().filter(|e| !e.label.is_empty()).count() < 6 {
                let _ = vision::recognize(&image, &mut obs);
            }
            let mut rgba = capture::rgba(&image, w, h)?;
            obs.fingerprint = crate::fingerprint(&obs, &rgba);
            obs.png = crate::mark_png(&obs, &mut rgba, w, h)?;
        } else {
            obs.fingerprint = crate::fingerprint(&obs, &[]);
        }
        ensure!(
            frontmost()?.0 == pid
                && ax_window(&ax).as_deref() == Some(&*win)
                && ax_text(&win, "AXTitle") == obs.title,
            "Focus changed while observing"
        );
        Ok(obs)
    })
}
