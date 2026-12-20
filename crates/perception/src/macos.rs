mod capture;
mod desktop;
mod input;
mod vision;
pub use desktop::Desktop;
pub(crate) use input::focused_value_matches;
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
    CGDisplayBounds, CGEvent, CGMainDisplayID, CGPreflightScreenCaptureAccess, CGRectContainsRect,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use skyhand_core::{Element, Observation, Pointer, Policy, WindowFrame};

pub fn accessibility_permission() -> bool {
    // SAFETY: AXIsProcessTrusted has no preconditions and does not prompt.
    unsafe { AXIsProcessTrusted() }
}

pub fn permissions() -> (bool, bool) {
    (CGPreflightScreenCaptureAccess(), accessibility_permission())
}

/// The daemon and CLI have no UI event loop. Register them as background-only
/// before contacting the window server so macOS doesn't track them as extra
/// accessory apps. The bar and pointer run in separate UI processes and must
/// never call this.
pub fn background() {
    use objc2_application_services::{
        TransformProcessType, kCurrentProcess, kProcessTransformToBackgroundApplication,
    };
    let current = [0, kCurrentProcess];
    // SAFETY: a process serial number is two 32-bit integers, high half first,
    // and `current` outlives the call. Without a window server this only
    // returns an error, and then there is no Dock either.
    let _ = unsafe {
        TransformProcessType(
            current.as_ptr().cast(),
            kProcessTransformToBackgroundApplication,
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

type WindowInfo = CFDictionary<CFString, CFType>;

fn visible_windows() -> Option<CFRetained<CFArray<WindowInfo>>> {
    let windows = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )?;
    // SAFETY: the window list is a front-to-back array of CF dictionaries with
    // string keys. Each value is type checked before use.
    Some(unsafe { CFRetained::cast_unchecked(windows) })
}

/// The window a pending command referred to before opening System Settings.
/// No AX handle, title, contents or screenshot is needed to remember it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionTarget {
    pid: i32,
    number: u32,
}

#[derive(PartialEq)]
struct PermissionWindow {
    target: PermissionTarget,
    frame: CGRect,
    behind_skyhand: bool,
}

impl PermissionWindow {
    fn can_resume(&self, count_windows: impl FnOnce() -> Option<usize>) -> bool {
        // prepare(true) can activate an app, but can't choose which of its
        // windows will come forward. Let the user choose if there are several.
        !self.behind_skyhand || count_windows() == Some(1)
    }
}

impl PermissionTarget {
    fn candidate(
        active: i32,
        skyhand_active: bool,
        pid: i32,
        number: u32,
        bundle: &str,
    ) -> Option<Self> {
        if active <= 0 || pid <= 0 || number == 0 || (!skyhand_active && active != pid) {
            return None;
        }
        let id = bundle.to_ascii_lowercase();
        if id.is_empty()
            || [
                "com.apple.systempreferences",
                "com.apple.systemsettings",
                "com.apple.securityagent",
                "com.apple.securityui",
                "com.apple.loginwindow",
                "com.apple.coreauthui",
                "com.apple.localauthentication",
                "com.apple.usernotificationcenter",
                "com.apple.appkit.xpc.openandsavepanelservice",
            ]
            .iter()
            .any(|blocked| id.starts_with(blocked))
        {
            return None;
        }
        Some(Self { pid, number })
    }

    /// Recheck after permission is granted, without activating any application.
    /// Only inspect window identity, role and geometry, never user contents.
    pub fn current_key(&self) -> Option<u64> {
        autoreleasepool(|_| {
            // SAFETY: this checks trust without prompting. The PID was verified
            // by the WindowServer snapshot and AX messaging has a short timeout.
            if !unsafe { AXIsProcessTrusted() } {
                return None;
            }
            let snapshot = permission_window()?;
            if snapshot.target != *self {
                return None;
            }
            let app = unsafe { AXUIElement::new_application(self.pid) };
            unsafe { app.set_messaging_timeout(0.1) };
            if !snapshot
                .can_resume(|| Some(ax_attr(&app, "AXWindows")?.downcast_ref::<CFArray>()?.len()))
            {
                return None;
            }
            let window = ax_window(&app)?;
            (owned_by(&window, self.pid)
                && ax_bounds(&window)
                    .is_some_and(|bounds| capture::same_frame(snapshot.frame, bounds))
                && standard_window(&window)
                && permission_window() == Some(snapshot))
            .then(|| ax_window_key(self.pid, &window))
        })
    }
}

fn standard_window(window: &AXUIElement) -> bool {
    ax_text(window, "AXRole") == "AXWindow"
        && ax_text(window, "AXSubrole") == "AXStandardWindow"
        && ax_text(window, "AXMinimized") == "false"
        && attribute(window, "AXModal").is_ok_and(|modal| {
            modal.is_none_or(|v| v.downcast_ref::<CFBoolean>().is_some_and(|v| !v.as_bool()))
        })
        && attribute(window, "AXSheets").is_ok_and(|sheets| {
            sheets.is_none_or(|v| v.downcast_ref::<CFArray>().is_some_and(|v| v.is_empty()))
        })
}

fn system_settings(bundle: Option<&str>, executable: Option<&str>) -> bool {
    bundle == Some("com.apple.systempreferences")
        && executable
            == Some("/System/Applications/System Settings.app/Contents/MacOS/System Settings")
}

/// Bind the AX window to the WindowServer identity too. A different window
/// restored to the same location is never covered by a previous review.
fn settings_window_number(pid: i32, bounds: CGRect) -> Option<u32> {
    let mut matched = None;
    for info in visible_windows()?.iter() {
        // SAFETY: these immutable keys are provided by Core Graphics.
        let (owner, layer, frame, number) = unsafe {
            (
                kCGWindowOwnerPID,
                kCGWindowLayer,
                kCGWindowBounds,
                kCGWindowNumber,
            )
        };
        let integer = |key: &CFString| info.get(key)?.downcast_ref::<CFNumber>()?.as_i32();
        if integer(owner)? != pid || integer(layer)? != 0 {
            continue;
        }
        let dictionary = info.get(frame)?;
        let mut rect = CGRect::default();
        // SAFETY: the dictionary is retained and rect is live for the call.
        if !unsafe {
            CGRectMakeWithDictionaryRepresentation(
                Some(dictionary.downcast_ref::<CFDictionary>()?),
                &mut rect,
            )
        } {
            return None;
        }
        if capture::same_frame(bounds, rect) {
            let id = u32::try_from(integer(number)?).ok()?;
            if id == 0 || matched.replace(id).is_some() {
                return None;
            }
        }
    }
    matched
}

/// Validate a direct close request without launching, activating, or sending
/// input. A visible title, app name, or a control labeled "Close" isn't enough.
/// Return a local identity for the verified process and WindowServer window.
pub fn verify_settings_window(obs: &Observation) -> Result<u64> {
    settings_window(obs, |identity, _| identity)
}

/// Only the native window's own close control supplies the visual target.
/// Its position never determines where input is sent.
pub fn settings_close_point(obs: &Observation) -> Result<(i32, i32)> {
    settings_window(obs, |_, close| ax_bounds(close))?
        .map(|rect| {
            (
                (rect.origin.x + rect.size.width / 2.).round() as i32,
                (rect.origin.y + rect.size.height / 2.).round() as i32,
            )
        })
        .context("No visible Settings close button")
}

fn settings_window<T>(obs: &Observation, read: impl FnOnce(u64, &AXUIElement) -> T) -> Result<T> {
    ensure!(
        obs.app == "System Settings"
            && obs.window != 0
            && obs.frame.is_some()
            && obs.region.is_none()
            && !obs.secure
            && !obs.elements.iter().any(|e| e.focused && e.secure),
        "Bring the System Settings window to the front, then ask again."
    );
    autoreleasepool(|_| {
        let app = front()?;
        let pid = app.processIdentifier();
        ensure!(
            system_settings(
                app.bundleIdentifier().map(|id| id.to_string()).as_deref(),
                app.executableURL()
                    .and_then(|url| url.path())
                    .map(|s| s.to_string())
                    .as_deref(),
            ),
            "The active app isn't macOS System Settings."
        );
        // SAFETY: front() provides a live, positive PID. Bound all AX requests.
        let ax = unsafe { AXUIElement::new_application(pid) };
        unsafe { ax.set_messaging_timeout(0.2) };
        let element = |owner: &AXUIElement, key| {
            ax_attr(owner, key).and_then(|v| v.downcast::<AXUIElement>().ok())
        };
        let window = element(&ax, "AXFocusedWindow").context("No focused Settings window")?;
        ensure!(
            owned_by(&window, pid)
                && ax_window_key(pid, &window) == obs.window
                && window_frame(&window) == obs.frame
                && ax_text(&window, "AXTitle") == obs.title
                && standard_window(&window),
            "The Settings window changed or has a dialog open."
        );
        let number = ax_bounds(&window)
            .and_then(|bounds| settings_window_number(pid, bounds))
            .context("Cannot identify a single System Settings window.")?;
        let close = element(&window, "AXCloseButton").context("No window close button")?;
        ensure!(
            owned_by(&close, pid)
                && ax_text(&close, "AXSubrole") == "AXCloseButton"
                && ax_text(&close, "AXEnabled") == "true"
                && element(&ax, "AXFocusedUIElement").is_some_and(|el| !ax_secure(&el))
                && element(&ax, "AXFocusedWindow").as_deref() == Some(&*window)
                && front()?.processIdentifier() == pid,
            "The Settings window can no longer be closed safely."
        );
        Ok(read(crate::window_key(pid as u32, number), &close))
    })
}

/// Snapshot before prompting. Works without Accessibility or Screen Recording.
pub fn permission_target() -> Option<PermissionTarget> {
    autoreleasepool(|_| permission_window().map(|snapshot| snapshot.target))
}

fn permission_window() -> Option<PermissionWindow> {
    let active = front().ok()?;
    let active_pid = active.processIdentifier();
    let own = skyhand(&active);
    for info in visible_windows()?.iter() {
        // SAFETY: these system-provided keys are immutable.
        let (layer, owner, number, alpha, bounds) = unsafe {
            (
                kCGWindowLayer,
                kCGWindowOwnerPID,
                kCGWindowNumber,
                kCGWindowAlpha,
                kCGWindowBounds,
            )
        };
        let integer = |key: &CFString| info.get(key)?.downcast_ref::<CFNumber>()?.as_i32();
        if integer(layer)? != 0 {
            continue;
        }
        let pid = integer(owner)?;
        let app = running(pid)?;
        if skyhand(&app) {
            continue;
        }
        // Never search farther down the stack past a dialog, an unknown
        // owner, System Settings, or a different foreground application.
        if app.activationPolicy() != NSApplicationActivationPolicy::Regular
            || app.isHidden()
            || app.isTerminated()
            || info.get(alpha)?.downcast_ref::<CFNumber>()?.as_f64()? <= 0.
        {
            return None;
        }
        let target = PermissionTarget::candidate(
            active_pid,
            own,
            pid,
            integer(number)?.try_into().ok()?,
            &app.bundleIdentifier()?.to_string(),
        )?;
        let mut frame = CGRect::default();
        let dictionary = info.get(bounds)?;
        // SAFETY: the dictionary is retained and frame stays valid through the call.
        let valid = unsafe {
            CGRectMakeWithDictionaryRepresentation(
                Some(dictionary.downcast_ref::<CFDictionary>()?),
                &mut frame,
            )
        };
        return (valid
            && frame.size.width > 0.
            && frame.size.height > 0.
            && front().ok()?.processIdentifier() == active_pid)
            .then_some(PermissionWindow {
                target,
                frame,
                behind_skyhand: own,
            });
    }
    None
}

/// Ordinary visible windows, in front-to-back order. No titles or pixels.
fn window_apps() -> Result<Vec<Retained<NSRunningApplication>>> {
    let windows = visible_windows().context("Could not inspect running apps")?;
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
            if bundle == Some("com.apple.systempreferences") {
                return system_settings(
                    app.bundleIdentifier().map(|s| s.to_string()).as_deref(),
                    app.executableURL()
                        .and_then(|url| url.path())
                        .map(|s| s.to_string())
                        .as_deref(),
                );
            }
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
    is_secure(el, &role)
}

fn is_secure(el: &AXUIElement, role: &str) -> bool {
    checked_name(el, role).is_none()
}

/// Text controls already need their accessible names checked for protected
/// fields. Keep that result for the label instead of making the same AX
/// requests again for every text node. Non-text names are read only on demand.
fn checked_name(el: &AXUIElement, role: &str) -> Option<String> {
    // A normal text field and a secure one can share the same role. Do not
    // read AXValue when its subrole was unavailable because inspection failed.
    if role.is_empty()
        || role.contains("Secure")
        || attribute(el, "AXSubrole").ok()?.is_some_and(|value| {
            value
                .downcast_ref::<CFString>()
                .is_none_or(|s| s.to_string().contains("Secure"))
        })
    {
        return None;
    }
    let mut name = String::new();
    if role.contains("Text") || ax_text_role(role) {
        for key in [
            "AXTitle",
            "AXDescription",
            "AXPlaceholderValue",
            "AXIdentifier",
        ] {
            let Some(value) = attribute(el, key).ok()? else {
                continue;
            };
            let value = value.downcast_ref::<CFString>()?.to_string();
            let field = value.to_lowercase();
            if [
                "password",
                "passcode",
                "passphrase",
                "security code",
                "securetext",
            ]
            .iter()
            .any(|s| field.contains(s))
            {
                return None;
            }
            if key != "AXIdentifier" && name.is_empty() {
                name = value.trim().chars().take(180).collect();
            }
        }
    }
    Some(name)
}

pub fn ax_label(el: &AXUIElement) -> String {
    let role = ax_text(el, "AXRole");
    checked_name(el, &role)
        .map(|name| label(el, &role, name))
        .unwrap_or_default()
}

fn label(el: &AXUIElement, role: &str, mut name: String) -> String {
    if !role.contains("Text") && !ax_text_role(role) {
        name = ["AXTitle", "AXDescription", "AXPlaceholderValue"]
            .into_iter()
            .map(|a| ax_text(el, a))
            .find(|s| !s.is_empty())
            .unwrap_or_default();
    }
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

/// A floating panel or a different app can cover part of the active window.
/// Verify the hit without reading its AXValue or adding any new labels.
fn pointer(obs: &Observation, pid: i32, win: &AXUIElement) -> Option<Pointer> {
    let point = CGEvent::location(Some(&*CGEvent::new(None)?));
    if !point.x.is_finite() || !point.y.is_finite() {
        return None;
    }
    let mut pointer = crate::pointer::locate(obs, point.x.floor() as i32, point.y.floor() as i32)?;
    // SAFETY: the system-wide handle is owned here, and the output slot
    // remains live throughout the synchronous AX hit test.
    let mut raw = std::ptr::null();
    let status = unsafe {
        AXUIElement::new_system_wide().copy_element_at_position(
            point.x as f32,
            point.y as f32,
            NonNull::from(&mut raw),
        )
    };
    if status != AXError::Success {
        return None;
    }
    // SAFETY: the AX Copy rule transfers a +1 reference on success.
    let mut hit = unsafe { CFRetained::from_raw(NonNull::new(raw.cast_mut())?) };
    if !owned_by(&hit, pid)
        || (&*hit != win && ax_attr(&hit, "AXWindow")?.downcast_ref::<AXUIElement>()? != win)
    {
        return None;
    }
    let mut role = ax_text(&hit, "AXRole");
    if is_secure(&hit, &role) {
        return None;
    }
    if let Some(id) = pointer.target.take() {
        let el = obs.element(id).ok()?;
        // AX can report the label inside a field or button. Never advertise a
        // covered target from geometry unless the native hit agrees.
        for _ in 0..4 {
            if &*hit == win {
                break;
            }
            if role == el.role
                && ax_bounds(&hit).is_some_and(|r| {
                    (
                        r.origin.x.round() as i32,
                        r.origin.y.round() as i32,
                        r.size.width.round() as u32,
                        r.size.height.round() as u32,
                    ) == (el.x, el.y, el.w, el.h)
                })
            {
                pointer.target = Some(id);
                break;
            }
            let Some(parent) = ax_attr(&hit, "AXParent").and_then(|p| p.downcast().ok()) else {
                break;
            };
            if !owned_by(&parent, pid) {
                return None;
            }
            role = ax_text(&parent, "AXRole");
            if is_secure(&parent, &role) {
                return None;
            }
            hit = parent;
        }
    }
    Some(pointer)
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
            let name = checked_name(&node, &role);
            let secure = name.is_none();
            let focused = ax_text(&node, "AXFocused") == "true";
            if secure && focused {
                obs.secure = true;
            }
            if let Some(rect) = ax_bounds(&node) {
                let label = name
                    .map(|name| label(&node, &role, name))
                    .unwrap_or_default();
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
    inspect(pixels, policy, region, true)
}

/// The safety recheck for a screenshot needs the current tree, not another
/// pointer sample. Only the outer observation will be shown to the model.
pub(super) fn recheck(policy: &Policy) -> Result<Observation> {
    inspect(false, policy, None, false)
}

fn inspect(
    pixels: bool,
    policy: &Policy,
    region: Option<skyhand_core::Region>,
    sample_pointer: bool,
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
        if sample_pointer {
            obs.pointer = pointer(&obs, pid, &win);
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
    fn close_settings_requires_both_apple_identity_and_system_executable() {
        let bundle = Some("com.apple.systempreferences");
        let installed =
            Some("/System/Applications/System Settings.app/Contents/MacOS/System Settings");
        assert!(system_settings(bundle, installed));
        assert!(!system_settings(bundle, None));
        assert!(!system_settings(None, installed));
        assert!(!system_settings(Some("other.systempreferences"), installed));
        assert!(!system_settings(
            bundle,
            Some("/Applications/System Settings.app/Contents/MacOS/System Settings")
        ));
    }

    #[test]
    fn pending_permission_follows_only_the_same_app_and_window() {
        let capture = |active, own, pid, window| {
            PermissionTarget::candidate(active, own, pid, window, "com.example.editor")
        };
        let expected = capture(10, false, 10, 100).unwrap();
        assert_eq!(capture(42, true, 10, 100).as_ref(), Some(&expected));
        assert_eq!(capture(10, false, 10, 100).as_ref(), Some(&expected));
        assert_ne!(capture(10, false, 10, 101).as_ref(), Some(&expected));
        assert_ne!(capture(20, false, 20, 100).as_ref(), Some(&expected));
        assert!(capture(42, false, 10, 100).is_none());
        assert!(capture(42, true, 10, 0).is_none());
        assert!(capture(0, true, 10, 100).is_none());
    }

    #[test]
    fn behind_skyhand_only_a_single_window_can_be_restored_by_activating_the_app() {
        let mut snapshot = PermissionWindow {
            target: PermissionTarget {
                pid: 11,
                number: 150,
            },
            frame: CGRect::default(),
            behind_skyhand: true,
        };
        assert!(!snapshot.can_resume(|| None));
        assert!(!snapshot.can_resume(|| Some(0)));
        assert!(!snapshot.can_resume(|| Some(2)));
        assert!(snapshot.can_resume(|| Some(1)));
        snapshot.behind_skyhand = false;
        assert!(snapshot.can_resume(|| panic!("The user has already selected the window")));
    }

    #[test]
    fn settings_and_system_dialogs_cannot_inherit_a_pending_request() {
        for bundle in [
            "",
            "com.apple.systempreferences",
            "com.apple.SystemSettings",
            "com.apple.systempreferences.Privacy",
            "com.apple.SecurityAgent",
            "com.apple.CoreAuthUI",
            "com.apple.loginwindow",
            "com.apple.appkit.xpc.openAndSavePanelService",
        ] {
            for own in [false, true] {
                assert!(PermissionTarget::candidate(12, own, 12, 100, bundle).is_none());
            }
        }
    }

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
