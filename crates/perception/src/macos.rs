mod capture;
mod desktop;
mod input;
mod vision;
pub use desktop::Desktop;
pub use input::{ax_input_key, ax_text_role};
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
    CGDisplayBounds, CGMainDisplayID, CGPreflightScreenCaptureAccess, CGRectContainsRect,
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowLayer, kCGWindowOwnerPID,
};
use skyhand_core::{Element, Observation, Policy, WindowFrame};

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

/// AXUIElement implements Hash via the public CFHash API. The same element
/// can be returned as a different retained object on the next read.
pub fn front_window() -> Result<u64> {
    focused_window(|id, _| id)
}

pub fn ax_window_key(pid: i32, win: &AXUIElement) -> u64 {
    crate::window_key(pid as u32, win)
}

/// The fast guide poll never walks the focused window's descendants.
pub fn front_frame() -> Result<(u64, Option<WindowFrame>)> {
    focused_window(|id, win| (id, window_frame(win)))
}

fn focused_window<T>(read: impl FnOnce(u64, &AXUIElement) -> T) -> Result<T> {
    autoreleasepool(|_| {
        let (pid, _) = frontmost()?;
        // SAFETY: a running, positive PID, with a bounded timeout on this handle.
        let ax = unsafe { AXUIElement::new_application(pid) };
        unsafe { ax.set_messaging_timeout(0.2) };
        let win = ax_window(&ax).context("No focused window")?;
        let result = read(ax_window_key(pid, &win), &win);
        ensure!(frontmost()?.0 == pid, "Focus changed");
        Ok(result)
    })
}

/// Ordinary visible windows, in front-to-back order. No titles or pixels.
fn window_apps() -> Result<Vec<Retained<NSRunningApplication>>> {
    let windows = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )
    .context("Could not inspect running apps")?;
    // SAFETY: the window list is a front-to-back array of CF dictionaries with
    // string keys. Each value is type checked before use.
    let windows = unsafe { windows.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let mut seen = std::collections::HashSet::new();
    Ok(windows
        .iter()
        .filter_map(|window| {
            let number = |key: &CFString| window.get(key)?.downcast_ref::<CFNumber>()?.as_i32();
            // SAFETY: system-provided immutable keys, valid for process lifetime.
            let (layer, owner) = unsafe { (kCGWindowLayer, kCGWindowOwnerPID) };
            if number(layer)? != 0 {
                return None;
            }
            let pid = number(owner)?;
            if !seen.insert(pid) {
                return None;
            }
            running(pid).filter(|app| {
                app.activationPolicy() == NSApplicationActivationPolicy::Regular && !skyhand(app)
            })
        })
        .collect())
}

/// A positive result means the app was already active or accepted a request
/// to come forward. Never choose between processes with the same name.
pub fn activate_existing(
    name: &str,
    bundle: Option<&str>,
    check: &dyn Fn() -> Result<()>,
) -> Result<Option<i32>> {
    autoreleasepool(|_| {
        let before = front().ok().map(|app| app.processIdentifier());
        let candidates = window_apps()?;
        let mut matching = candidates.iter().filter(|app| {
            app_matches(
                name,
                bundle,
                app.localizedName().map(|s| s.to_string()).as_deref(),
                app.bundleIdentifier().map(|s| s.to_string()).as_deref(),
            )
        });
        let Some(target) = matching.next() else {
            return Ok(None);
        };
        ensure!(
            matching.next().is_none(),
            "More than one running app matches. Switch to the one you want."
        );
        let pid = target.processIdentifier();
        if front().is_ok_and(|current| current.processIdentifier() == pid) {
            return Ok(Some(pid));
        }
        ensure!(
            front().ok().map(|app| app.processIdentifier()) == before,
            "Focus changed"
        );
        check()?;
        Ok(target
            .activateWithOptions(NSApplicationActivationOptions::empty())
            .then_some(pid))
    })
}

fn app_matches(
    name: &str,
    bundle: Option<&str>,
    actual_name: Option<&str>,
    actual_bundle: Option<&str>,
) -> bool {
    match bundle {
        Some(expected) => actual_bundle == Some(expected),
        None => actual_name.is_some_and(|actual| actual.eq_ignore_ascii_case(name.trim())),
    }
}

/// Get ready to read a window. Returns false if no app has a window to read.
/// `switch` lets a task that starts from Skyhand continue in the app behind it.
/// This changes the active app but never sends input.
pub fn prepare(switch: bool) -> Result<bool> {
    autoreleasepool(|_| {
        // Launch Services can briefly have no front process. During a handoff
        // back from the command bar, the UI may already be restoring focus.
        let mut active = front();
        for _ in 0..8 {
            if active.as_ref().is_ok_and(|app| switch || !skyhand(app)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            active = front();
        }
        let Ok(app) = active else {
            // A desktop observation only allows opening an app or a website.
            return Ok(false);
        };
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
        ensure!(switch, "Return to the target window");
        let Some(next) = window_apps()?.into_iter().next() else {
            return Ok(false);
        };
        let pid = next.processIdentifier();
        let current = front()?.processIdentifier();
        if current == pid {
            return Ok(true);
        }
        ensure!(current == app.processIdentifier(), "Focus changed");
        next.activateWithOptions(NSApplicationActivationOptions::empty());
        for _ in 0..40 {
            if let Ok(active) = front() {
                if active.processIdentifier() == pid {
                    return Ok(true);
                }
                ensure!(skyhand(&active), "Focus changed");
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        anyhow::bail!("Return to the target window")
    })
}

pub fn ax_attr(el: &AXUIElement, key: &str) -> Option<CFRetained<CFType>> {
    attribute(el, key).ok().flatten()
}

/// A missing optional attribute is normal. A timeout or invalid object means
/// we did not inspect the entire subtree and cannot safely capture it.
fn attribute(el: &AXUIElement, key: &str) -> Result<Option<CFRetained<CFType>>> {
    let mut value = std::ptr::null();
    // SAFETY: the output slot is valid until this synchronous call returns.
    let status =
        unsafe { el.copy_attribute_value(&CFString::from_str(key), NonNull::from(&mut value)) };
    if matches!(status, AXError::AttributeUnsupported | AXError::NoValue) {
        return Ok(None);
    }
    ensure!(status == AXError::Success, "Could not inspect {key}");
    let value = NonNull::new(value.cast_mut()).context("Empty accessibility attribute")?;
    // SAFETY: the AX Copy rule transfers a +1 reference for non-null results.
    Ok(Some(unsafe { CFRetained::from_raw(value) }))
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
    // A normal text field and a secure one can share the same role. Do not
    // read AXValue when its subrole was unavailable because inspection failed.
    let protected = match attribute(el, "AXSubrole") {
        Ok(None) => false,
        Ok(Some(value)) => value
            .downcast_ref::<CFString>()
            .is_none_or(|s| s.to_string().contains("Secure")),
        Err(_) => true,
    };
    if role.contains("Secure") || protected {
        return true;
    }
    (role.contains("Text") || ax_text_role(role))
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
            | "AXSearchField"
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

fn window_frame(win: &AXUIElement) -> Option<WindowFrame> {
    let rect = ax_bounds(win)?;
    let display = CGMainDisplayID();
    let bounds = CGDisplayBounds(display);
    // The AppKit guide uses the main display. A window spanning displays
    // has no unique display for translating the guide.
    Some(WindowFrame {
        x: rect.origin.x.round() as i32,
        y: rect.origin.y.round() as i32,
        w: rect.size.width.round() as u32,
        h: rect.size.height.round() as u32,
        display: if CGRectContainsRect(bounds, rect) {
            u64::from(display)
        } else {
            0
        },
    })
}

fn children(
    node: &AXUIElement,
    queue: &mut std::collections::VecDeque<CFRetained<AXUIElement>>,
) -> Result<()> {
    let Some(value) = attribute(node, "AXChildren")? else {
        return Ok(());
    };
    let children = value
        .downcast::<CFArray>()
        .ok()
        .context("Invalid child list")?;
    // SAFETY: AXChildren is a CF array of CF objects. Each element is
    // type checked before using any AXUIElement methods.
    let children = unsafe { children.cast_unchecked::<CFType>() };
    let limit = 640 - queue.len();
    for child in children.iter().take(limit) {
        queue.push_back(
            child
                .downcast::<AXUIElement>()
                .ok()
                .context("Invalid child")?,
        );
    }
    ensure!(children.len() <= limit, "Too many controls");
    Ok(())
}

fn owned_by(node: &AXUIElement, pid: i32) -> bool {
    let mut owner = 0;
    // SAFETY: the PID slot is live until this synchronous call returns.
    let result = unsafe { node.pid(NonNull::from(&mut owner)) };
    result == AXError::Success && owner == pid
}

fn tree(root: &AXUIElement, obs: &mut Observation, owner: Option<i32>) {
    let mut queue = std::collections::VecDeque::new();
    let mut current = Some(root.retain());
    let mut visited = 0;
    while let Some(node) = current {
        visited += 1;
        if visited > 640
            || obs.elements.len() >= 180
            || owner.is_some_and(|pid| !owned_by(&node, pid))
        {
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
                    || ax_text_role(&role)
                    || matches!(role.as_str(), "AXButton" | "AXCheckBox" | "AXRadioButton")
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
            } else if secure {
                // Even an unfocused field with unknown bounds blocks pixels.
                obs.partial = true;
            }
            if !secure && children(&node, &mut queue).is_err() {
                obs.partial = true;
            }
        } else {
            obs.partial = true;
        }
        current = queue.pop_front();
    }
}

pub fn observe(pixels: bool, policy: &Policy) -> Result<Observation> {
    observe_selected(pixels, policy, None)
}

pub(super) fn observe_selected(
    pixels: bool,
    policy: &Policy,
    region: Option<skyhand_core::Region>,
) -> Result<Observation> {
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
        // The front process can switch before its window is exposed to AX.
        // Poll only this PID, only before reading content, never after input.
        let mut win = ax_window(&ax);
        let began = std::time::Instant::now();
        while win.is_none() && began.elapsed() < std::time::Duration::from_millis(250) {
            // SAFETY: no arguments and does not prompt for permissions.
            if !unsafe { AXIsProcessTrusted() } {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            ensure!(frontmost()?.0 == pid, "Focus changed during activation");
            win = ax_window(&ax);
        }
        let win = win.context("Cannot read the focused window. Check Accessibility permission.")?;
        let title = ax_text(&win, "AXTitle");
        ensure!(policy.allows(&app, &title), "This window is protected");
        let focus = attribute(&ax, "AXFocusedUIElement")?;
        let secure = focus
            .as_deref()
            .is_some_and(|value| value.downcast_ref::<AXUIElement>().is_none_or(ax_secure));
        let display = CGDisplayBounds(CGMainDisplayID());
        let mut obs = Observation {
            window: ax_window_key(pid, &win),
            region,
            frame: window_frame(&win),
            app,
            title,
            secure,
            width: display.size.width as u32,
            height: display.size.height as u32,
            ..Default::default()
        };
        tree(&win, &mut obs, None);
        if !obs.secure {
            input::confirm(
                &mut obs,
                pid,
                &ax,
                &win,
                focus
                    .as_deref()
                    .and_then(|v| v.downcast_ref::<AXUIElement>()),
            )?;
        }
        if let Some(r) = region {
            r.verify(&obs)?;
        }
        ensure!(
            obs.frame == window_frame(&win),
            "Window moved during inspection"
        );
        if pixels {
            crate::allow_capture(&obs)?;
            let frame = ax_bounds(&win).context("Window bounds unavailable")?;
            let (w, h) = crate::compact_size(obs.width, obs.height);
            let image = capture::capture(pid, frame, &obs.title, w, h)?;
            crate::recheck_capture(&obs, policy)?;
            ensure!(
                ax_bounds(&win).is_some_and(|now| capture::same_frame(frame, now)),
                "Window moved during capture"
            );
            if region.is_none() && obs.elements.iter().filter(|e| !e.label.is_empty()).count() < 6 {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_apps_require_an_exact_name_or_the_selected_browser_bundle() {
        assert!(app_matches("notes", None, Some("Notes"), None));
        assert!(!app_matches("Notes", None, Some("Notes Helper"), None));
        assert!(!app_matches("Notes", None, None, Some("Notes")));
        let chrome = Some("com.google.Chrome");
        assert!(app_matches(
            "Google Chrome",
            chrome,
            Some("Google Chrome"),
            chrome
        ));
        assert!(!app_matches(
            "Google Chrome",
            chrome,
            Some("Google Chrome"),
            Some("other")
        ));
        assert!(!app_matches(
            "Google Chrome",
            chrome,
            Some("Google Chrome"),
            None
        ));
    }
}
